import java.io.BufferedOutputStream;
import java.io.DataOutputStream;
import java.io.FileOutputStream;
import java.io.IOException;
import java.io.PrintWriter;
import java.lang.reflect.Method;
import java.nio.file.Files;
import java.nio.file.Path;
import java.util.ArrayList;
import java.util.Comparator;
import java.util.HashMap;
import java.util.HashSet;
import java.util.LinkedHashMap;
import java.util.List;
import java.util.Map;
import java.util.Set;
import net.minecraft.SharedConstants;
import net.minecraft.core.BlockPos;
import net.minecraft.core.Holder;
import net.minecraft.core.HolderGetter;
import net.minecraft.core.HolderLookup;
import net.minecraft.core.IdMapper;
import net.minecraft.core.QuartPos;
import net.minecraft.core.registries.Registries;
import net.minecraft.data.registries.VanillaRegistries;
import net.minecraft.resources.Identifier;
import net.minecraft.resources.ResourceKey;
import net.minecraft.server.Bootstrap;
import net.minecraft.util.Mth;
import net.minecraft.util.RandomSource;
import net.minecraft.world.level.ChunkPos;
import net.minecraft.world.level.LevelHeightAccessor;
import net.minecraft.world.level.biome.Biome;
import net.minecraft.world.level.biome.BiomeManager;
import net.minecraft.world.level.biome.NoiseBiomeResolver;
import net.minecraft.world.level.biome.Biomes;
import net.minecraft.world.level.biome.BiomeSource;
import net.minecraft.world.level.biome.TheEndBiomeSource;
import net.minecraft.world.level.biome.MultiNoiseBiomeSource;
import net.minecraft.world.level.biome.MultiNoiseBiomeSourceParameterLists;
import net.minecraft.world.level.block.Block;
import net.minecraft.world.level.block.Blocks;
import net.minecraft.world.level.block.state.BlockState;
import net.minecraft.world.level.chunk.ChunkAccess;
import net.minecraft.world.level.chunk.ChunkGenerator;
import net.minecraft.world.level.chunk.PalettedContainerFactory;
import net.minecraft.world.level.chunk.ProtoChunk;
import net.minecraft.world.level.chunk.Strategy;
import net.minecraft.world.level.chunk.UpgradeData;
import net.minecraft.world.level.dimension.DimensionType;
import net.minecraft.world.level.levelgen.Aquifer;
import net.minecraft.world.level.levelgen.Heightmap;
import net.minecraft.world.level.levelgen.LegacyRandomSource;
import net.minecraft.world.level.levelgen.NoiseBasedChunkGenerator;
import net.minecraft.world.level.levelgen.NoiseChunk;
import net.minecraft.world.level.levelgen.NoiseGeneratorSettings;
import net.minecraft.world.level.levelgen.PositionalRandomFactory;
import net.minecraft.world.level.levelgen.RandomState;
import net.minecraft.world.level.levelgen.RandomSupport;
import net.minecraft.world.level.levelgen.ChunkTerrainBuilder;
import net.minecraft.world.level.levelgen.material.MaterialRuleContext;
import net.minecraft.world.level.chunk.CarvingMask;
import net.minecraft.world.level.chunk.BlockColumn;
import net.minecraft.util.context.ContextMap;
import net.minecraft.world.level.levelgen.XoroshiroRandomSource;
import net.minecraft.world.level.levelgen.blending.Blender;
import net.minecraft.world.level.levelgen.densityfunction.DensityFunction;
import net.minecraft.world.level.levelgen.densityfunction.DensitySampler;
import net.minecraft.world.level.levelgen.densityfunction.DensityVolume;
import net.minecraft.world.level.levelgen.densityfunction.SamplerContext;
import net.minecraft.world.level.levelgen.densityfunction.ScopedDensityBuffer;
import net.minecraft.world.level.levelgen.synth.Noise;
import net.minecraft.world.level.levelgen.synth.NormalNoise;
import net.minecraft.world.level.levelgen.synth.SimplexNoise;
import net.minecraft.world.level.levelgen.NoiseColumn;

/**
 * Dumps reference values from Mojang's own classes for glowberry-terrain's parity tests.
 * Output goes to the directory given as the first argument. Never commit it.
 */
public final class Harness {
   static HolderLookup.Provider registries;
   static HolderLookup.RegistryLookup<NormalNoise> noises;
   static Holder<NoiseGeneratorSettings> settings;
   static NoiseBasedChunkGenerator generator;
   static PalettedContainerFactory containerFactory;
   static List<String> biomeNames = new ArrayList<>();
   static Map<Holder<Biome>, Integer> biomeIds = new HashMap<>();
   static LevelHeightAccessor HEIGHT = LevelHeightAccessor.create(-64, 384);
   /** A dimension argument selects its settings, biome source and output folder. */
   static boolean nether, end;
   /** The dimension's lowest block and height, and the part of it the noise fills. */
   static int minY = -64, levelHeight = 384, noiseMinY = -64, noiseHeight = 384;

   static final long[] SEEDS = {0L, 1L, -1L, 42L, 1234567890123456789L, -4172144997902289642L, 8091867987493326313L};

   private static HolderLookup.Provider loadPack(Path pack, Path out) throws IOException {
      Files.createDirectories(out);
      var packs = new ArrayList<net.minecraft.server.packs.PackResources>();
      packs.add(net.minecraft.server.packs.repository.ServerPacksSource.createVanillaPackSource().fullResources());
      var info = new net.minecraft.server.packs.PackLocationInfo("probe", net.minecraft.network.chat.Component.literal("probe"),
            net.minecraft.server.packs.repository.PackSource.DEFAULT, java.util.Optional.empty());
      packs.add(new net.minecraft.server.packs.PathPackResources(info, pack));
      var resources = new net.minecraft.server.packs.resources.MultiPackResourceManager(
         net.minecraft.server.packs.PackType.SERVER_DATA, packs);
      var builtin = net.minecraft.core.RegistryAccess.fromRegistryOfRegistries(net.minecraft.core.registries.BuiltInRegistries.REGISTRY);
      net.minecraft.tags.TagLoader.loadTagsForExistingRegistries(resources, builtin)
         .forEach(net.minecraft.core.Registry.PendingTags::apply);
      net.minecraft.world.level.block.Block.BLOCK_STATE_REGISTRY.forEach(net.minecraft.world.level.block.state.BlockBehaviour.BlockStateBase::initCache);
      var world = net.minecraft.resources.RegistryDataLoader.load(
         resources, builtin.listRegistries().toList(), net.minecraft.resources.RegistryDataLoader.WORLD_REGISTRIES, Runnable::run).join();
      var loaded = HolderLookup.Provider.create(java.util.stream.Stream.concat(builtin.listRegistries(), world.listRegistries()));
      try (var rows = new PrintWriter(Files.newBufferedWriter(out.resolve("overrides.tsv")))) {
         for (var registry : net.minecraft.resources.RegistryDataLoader.WORLD_REGISTRIES) {
            recordOverrides(loaded, registry, pack, rows);
         }
      }
      return loaded;
   }

   private static <T> void recordOverrides(HolderLookup.Provider loaded,
         net.minecraft.resources.RegistryDataLoader.RegistryData<T> registry, Path pack, PrintWriter rows) {
      var ops = net.minecraft.resources.RegistryOps.create(com.mojang.serialization.JsonOps.INSTANCE, loaded);
      var kind = registry.key().identifier().getPath();
      loaded.lookupOrThrow(registry.key()).listElements().forEach(entry -> {
         var id = entry.key().identifier();
         if (Files.exists(pack.resolve("data/" + id.getNamespace() + "/" + kind + "/" + id.getPath() + ".json"))) {
            rows.println(kind + "\t" + id + "\t" + registry.elementCodec().encodeStart(ops, entry.value()).getOrThrow());
         }
      });
   }

   public static void main(final String[] input) throws Exception {
      SharedConstants.tryDetectVersion();
      Bootstrap.bootStrap();
      String[] args = input;
      nether = args.length > 1 && args[1].equals("nether");
      end = args.length > 1 && args[1].equals("end");
      if (nether || end) {
         minY = 0;
         levelHeight = 256;
         noiseMinY = 0;
         noiseHeight = 128;
         HEIGHT = LevelHeightAccessor.create(minY, levelHeight);
         List<String> rest = new ArrayList<>(List.of(input));
         rest.remove(1);
         rest.set(0, Path.of(input[0]).resolve(input[1]).toString());
         args = rest.toArray(String[]::new);
      }
      String pack = System.getenv("PROBE_PACK");
      registries = pack == null ? VanillaRegistries.createWorldLookup() : loadPack(Path.of(pack), Path.of(args[0]));
      noises = registries.lookupOrThrow(Registries.NOISE);
      settings = registries.lookupOrThrow(Registries.NOISE_SETTINGS)
         .getOrThrow(end ? NoiseGeneratorSettings.END : nether ? NoiseGeneratorSettings.NETHER : NoiseGeneratorSettings.OVERWORLD);
      BiomeSource biomeSource = end ? TheEndBiomeSource.create(registries.lookupOrThrow(Registries.BIOME))
         : MultiNoiseBiomeSource.createFromPreset(
         registries.lookupOrThrow(Registries.MULTI_NOISE_BIOME_SOURCE_PARAMETER_LIST)
            .getOrThrow(nether ? MultiNoiseBiomeSourceParameterLists.NETHER : MultiNoiseBiomeSourceParameterLists.OVERWORLD)
      );
      generator = new NoiseBasedChunkGenerator(biomeSource, settings);

      HolderLookup.RegistryLookup<Biome> biomes = registries.lookupOrThrow(Registries.BIOME);
      List<Holder.Reference<Biome>> sorted = new ArrayList<>(biomes.listElements().toList());
      sorted.sort(Comparator.comparing(h -> h.key().identifier().toString()));
      IdMapper<Holder<Biome>> idMap = new IdMapper<>();
      for (Holder.Reference<Biome> biome : sorted) {
         biomeIds.put(biome, biomeNames.size());
         biomeNames.add(biome.key().identifier().toString());
         idMap.add(biome);
      }

      containerFactory = new PalettedContainerFactory(
         Strategy.createForBlockStates(Block.BLOCK_STATE_REGISTRY),
         Blocks.AIR.defaultBlockState(),
         null,
         biomes.getOrThrow(Biomes.PLAINS),
         Strategy.createForNoiseBiomes(idMap), null,
         Strategy.createForBiomes(idMap),
         null
      );
      Path out = Path.of(args[0]);
      Files.createDirectories(out);
      String what = args.length > 1 ? args[1] : "all";
      switch (what) {
         case "all" -> {
            if (end) {
               density(out);
               chunks(out, pickChunks());
               break;
            }
            if (nether) {
               noise(out);
               density(out);
               volumes(out);
               chunks(out, pickChunks());
               break;
            }
            random(out);
            noise(out);
            simplex(out);
            temperature(out);
            fluids(out, biomeSource);
            columns(out);
            density(out);
            volumes(out);
            chunks(out, pickChunks());
            carving(out);
         }
         case "random" -> random(out);
         case "noise" -> noise(out);
         case "simplex" -> simplex(out);
         case "temperature" -> temperature(out);
         case "fluids" -> fluids(out, biomeSource);
         case "columns" -> columns(out);
         case "columns-scan" -> scanColumns(out, args);
         case "density" -> density(out);
         case "volumes" -> volumes(out);
         case "chunks" -> chunks(out, pickChunks());
         case "wide" -> chunks(out, widePicks());
         case "carving" -> carving(out);
         case "chunk" -> chunks(out, List.of(new Pick(Long.parseLong(args[2]), Integer.parseInt(args[3]), Integer.parseInt(args[4]), "adhoc")));
         case "point" -> {
            RandomState state = randomState(Long.parseLong(args[2]));
            DensityFunction fn = function(args[3]);
            float v = state.sampleBlockValueUncached(fn, Integer.parseInt(args[4]), Integer.parseInt(args[5]), Integer.parseInt(args[6]));
            System.out.println(v + " " + hex(v));
         }
         case "volume" -> {
            // seed fn minX minY minZ sizeX sizeY sizeZ stepX stepY stepZ
            RandomState state = randomState(Long.parseLong(args[2]));
            DensityFunction fn = function(args[3]);
            DensityVolume volume = new DensityVolume(
               Integer.parseInt(args[7]), Integer.parseInt(args[8]), Integer.parseInt(args[9]),
               Integer.parseInt(args[4]), Integer.parseInt(args[5]), Integer.parseInt(args[6]),
               Integer.parseInt(args[10]), Integer.parseInt(args[11]), Integer.parseInt(args[12])
            );
            DensitySampler.Bound bound = state.samplersWithContext(SamplerContext.builder().enableCaches().build()).get(fn);
            try (ScopedDensityBuffer buffer = bound.sampleVolume(volume)) {
               for (int i = 0; i < volume.size(); i++) {
                  System.out.println(i + " " + buffer.get(i) + " " + hex(buffer.get(i)));
               }
            }
         }
         default -> throw new IllegalArgumentException(what);
      }
   }

   static RandomState randomState(final long seed) {
      return RandomState.createForTesting(noises, seed, settings.value());
   }

   /** A registered function by id, or one of the noise router's own as "router:final_density". */
   static DensityFunction function(final String name) throws Exception {
      if (name.startsWith("router:")) {
         Object router = settings.value().noiseRouter();
         String wanted = name.substring(7).replace("_", "");
         for (java.lang.reflect.RecordComponent part : router.getClass().getRecordComponents()) {
            if (part.getName().equalsIgnoreCase(wanted)) return (DensityFunction)part.getAccessor().invoke(router);
         }
         throw new IllegalArgumentException(name);
      }
      HolderLookup.RegistryLookup<DensityFunction> functions = registries.lookupOrThrow(Registries.DENSITY_FUNCTION);
      return functions.getOrThrow(ResourceKey.create(Registries.DENSITY_FUNCTION, Identifier.parse(name))).value();
   }

   static String hex(final float v) {
      return Integer.toHexString(Float.floatToRawIntBits(v));
   }

   static String hex(final double v) {
      return Long.toHexString(Double.doubleToRawLongBits(v));
   }

   // ---------------------------------------------------------------- random

   static void randomLines(final PrintWriter w, final String label, final java.util.function.Supplier<RandomSource> fresh) {
      RandomSource r = fresh.get();
      StringBuilder sb = new StringBuilder(label + " long :");
      for (int i = 0; i < 8; i++) sb.append(' ').append(r.nextLong());
      w.println(sb);
      for (int bound : new int[]{1, 2, 3, 10, 256, 1000, 1 << 30, Integer.MAX_VALUE}) {
         r = fresh.get();
         sb = new StringBuilder(label + " int " + bound + " :");
         for (int i = 0; i < 8; i++) sb.append(' ').append(r.nextInt(bound));
         w.println(sb);
      }
      r = fresh.get();
      sb = new StringBuilder(label + " float :");
      for (int i = 0; i < 8; i++) sb.append(' ').append(hex(r.nextFloat()));
      w.println(sb);
      r = fresh.get();
      sb = new StringBuilder(label + " double :");
      for (int i = 0; i < 8; i++) sb.append(' ').append(hex(r.nextDouble()));
      w.println(sb);
      r = fresh.get();
      sb = new StringBuilder(label + " bool :");
      for (int i = 0; i < 16; i++) sb.append(' ').append(r.nextBoolean() ? 1 : 0);
      w.println(sb);
      r = fresh.get();
      sb = new StringBuilder(label + " mixed :");
      sb.append(' ').append(r.nextInt()).append(' ').append(r.nextLong()).append(' ').append(r.nextInt(77));
      r.consumeCount(5);
      sb.append(' ').append(r.nextLong());
      RandomSource fork = r.fork();
      sb.append(' ').append(fork.nextLong()).append(' ').append(r.nextLong());
      w.println(sb);
   }

   static void positionalLines(final PrintWriter w, final String label, final PositionalRandomFactory factory) {
      for (String name : new String[]{"minecraft:terrain", "minecraft:aquifer", "minecraft:ore", "octave_-7", "minecraft:clay_bands", ""}) {
         RandomSource r = factory.fromHashOf(name);
         w.println(label + " hash " + (name.isEmpty() ? "-" : name) + " : " + r.nextLong() + " " + r.nextLong());
      }
      int[][] points = {{0, 0, 0}, {1, 2, 3}, {-1, -2, -3}, {30000000, 255, -30000000}, {-29999999, -64, 17}, {123456, 70, -654321}};
      for (int[] p : points) {
         RandomSource r = factory.at(p[0], p[1], p[2]);
         w.println(label + " at " + p[0] + " " + p[1] + " " + p[2] + " : " + r.nextLong() + " " + r.nextLong());
      }
      RandomSource r = factory.fromSeed(987654321L);
      w.println(label + " seed 987654321 : " + r.nextLong() + " " + r.nextLong());
   }

   static void random(final Path out) throws IOException {
      try (PrintWriter w = new PrintWriter(Files.newBufferedWriter(out.resolve("random.txt")))) {
         for (long seed : SEEDS) {
            randomLines(w, "xoroshiro " + seed, () -> new XoroshiroRandomSource(seed));
            randomLines(w, "legacy " + seed, () -> new LegacyRandomSource(seed));
            positionalLines(w, "xoroshiro_positional " + seed, new XoroshiroRandomSource(seed).forkPositional());
            positionalLines(w, "legacy_positional " + seed, new LegacyRandomSource(seed).forkPositional());
            w.println("obfuscate " + seed + " : " + BiomeManager.obfuscateSeed(seed));
            RandomSource g = new XoroshiroRandomSource(seed);
            w.println("xoroshiro " + seed + " gaussian : " + hex(g.nextGaussian()) + " " + hex(g.nextGaussian()) + " " + hex(g.nextGaussian()));
         }
         for (String name : new String[]{"", "a", "minecraft:terrain", "octave_-7", "The quick brown fox jumps over the lazy dog, repeatedly, for longer than one MD5 block."}) {
            RandomSupport.Seed128bit s = RandomSupport.seedFromHashOf(name);
            w.println("md5 " + (name.isEmpty() ? "-" : name.replace(' ', '_')) + " : " + s.seedLo() + " " + s.seedHi());
         }
         int[][] points = {{0, 0, 0}, {1, 2, 3}, {-1, -2, -3}, {30000000, 255, -30000000}, {-29999999, -64, 17}, {123456, 70, -654321}};
         for (int[] p : points) {
            w.println("getseed " + p[0] + " " + p[1] + " " + p[2] + " : " + Mth.getSeed(p[0], p[1], p[2]));
         }
      }
   }

   // ----------------------------------------------------------------- noise

   static final double[][] NOISE_POINTS = {
      {0, 0, 0}, {0.5, 0.25, 0.125}, {1, 2, 3}, {-1.5, 63.0, 17.25}, {1234.5, -40.0, -9876.25}, {100000.7, 300.0, -250000.3},
      {3.0e7, 64.0, -3.0e7}, {2.0e7, -64.0, 2.5e7}, {-17.0, 0.0, 33.0}, {0.001, 1000.0, -0.001}, {4.0e7, 5.0, 4.5e7}, {12.0, 0.0, 7.0}
   };

   static void simplex(final Path out) throws IOException {
      java.util.Random points = new java.util.Random(114);
      try (PrintWriter w = new PrintWriter(Files.newBufferedWriter(out.resolve("simplex.txt")))) {
         for (long seed : SEEDS) {
            var random = new LegacyRandomSource(seed);
            for (int layer = 0; layer < 3; layer++) {
               var noise = new SimplexNoise(random, true);
               for (double[] p : NOISE_POINTS)
                  w.println(seed + " " + layer + " " + p[0] + " " + p[2] + " : " + hex(noise.get(p[0], p[2])));
               for (int i = 0; i < 128; i++) {
                  double scale = i % 2 == 0 ? 2.0 : 6.0e7;
                  double x = (points.nextDouble() - 0.5) * scale, z = (points.nextDouble() - 0.5) * scale;
                  w.println(seed + " " + layer + " " + x + " " + z + " : " + hex(noise.get(x, z)));
               }
            }
         }
      }
   }

   /** Temperature and its snow and iceberg decisions at scattered blocks. */
   static void temperature(final Path out) throws Exception {
      HolderLookup.RegistryLookup<Biome> biomes = registries.lookupOrThrow(Registries.BIOME);
      var temperature = Biome.class.getDeclaredMethod("getHeightAdjustedTemperature", BlockPos.class, int.class);
      temperature.setAccessible(true);
      String[] names = {"frozen_ocean", "deep_frozen_ocean", "plains", "taiga", "snowy_taiga", "windswept_hills", "jagged_peaks", "stony_shore", "desert"};
      int[] heights = {-30, 63, 80, 81, 100, 130, 160, 200, 250, 319};
      java.util.Random random = new java.util.Random(7);
      try (PrintWriter w = new PrintWriter(Files.newBufferedWriter(out.resolve("temperature.txt")))) {
         for (int i = 0; i < 6000; i++) {
            String name = names[random.nextInt(names.length)];
            int x = random.nextInt(20001) - 10000, z = random.nextInt(20001) - 10000, y = heights[random.nextInt(heights.length)];
            int sea = switch (i % 3) { case 0 -> 25; case 1 -> 63; default -> 101; };
            writeTemperature(w, biomes, temperature, name, x, y, z, sea);
         }
         writeTemperature(w, biomes, temperature, "taiga", 16_777_217, 159, 20_000_001, 63);
         writeTemperature(w, biomes, temperature, "taiga", 16_777_217, 159, -25_000_003, 63);
         writeTemperature(w, biomes, temperature, "taiga", 16_777_219, 162, 20_000_001, 63);
         writeTemperature(w, biomes, temperature, "windswept_hills", 16_777_217, 119, 20_000_001, 63);
         for (int i = 0; i < 600; i++) {
            String name = names[random.nextInt(names.length)];
            int x = (1 << 24) + random.nextInt(16) - 8, z = 30_000_000 - random.nextInt(4096);
            int y = heights[random.nextInt(heights.length)];
            int sea = switch (i % 3) { case 0 -> 25; case 1 -> 63; default -> 101; };
            writeTemperature(w, biomes, temperature, name,
               (i & 1) == 0 ? x : -x, y, (i & 2) == 0 ? z : -z, sea);
         }
      }
   }

   static void writeTemperature(final PrintWriter w, final HolderLookup.RegistryLookup<Biome> biomes,
                                final java.lang.reflect.Method temperature, final String name,
                                final int x, final int y, final int z, final int sea) throws Exception {
      Biome biome = biomes.getOrThrow(ResourceKey.create(Registries.BIOME, Identifier.withDefaultNamespace(name))).value();
      BlockPos pos = new BlockPos(x, y, z);
      float exact = (float)temperature.invoke(biome, pos, sea);
      w.println("minecraft:" + name + " " + x + " " + y + " " + z + " " + sea + " : " +
         hex(exact) + " " + biome.coldEnoughToSnow(pos, sea) + " " + biome.shouldMeltFrozenOceanIcebergSlightly(pos, sea));
   }

   static void noise(final Path out) throws IOException {
      try (PrintWriter w = new PrintWriter(Files.newBufferedWriter(out.resolve("noise.txt")))) {
         for (long seed : new long[]{0L, 42L, -4172144997902289642L}) {
            RandomState state = randomState(seed);
            List<ResourceKey<NormalNoise>> keys = new ArrayList<>(noises.listElementIds().toList());
            keys.sort(Comparator.comparing(k -> k.identifier().toString()));
            for (ResourceKey<NormalNoise> key : keys) {
               String name = key.identifier().toString();
               if (!nether && name.contains("nether/")) continue;
               Noise n = state.getOrCreateNoise(key);
               for (double[] p : NOISE_POINTS) {
                  w.println("noise " + seed + " " + name + " " + hex(p[0]) + " " + hex(p[1]) + " " + hex(p[2]) + " : " + hex(n.get(p[0], p[1], p[2])));
               }
            }
         }
      }
   }

   // --------------------------------------------------------------- density

   static void density(final Path out) throws Exception {
      HolderLookup.RegistryLookup<DensityFunction> functions = registries.lookupOrThrow(Registries.DENSITY_FUNCTION);
      List<Holder.Reference<DensityFunction>> list = new ArrayList<>(functions.listElements().toList());
      list.sort(Comparator.comparing(h -> h.key().identifier().toString()));
      try (PrintWriter w = new PrintWriter(Files.newBufferedWriter(out.resolve("density.txt")))) {
         for (long seed : new long[]{0L, 42L, -4172144997902289642L}) {
            RandomState state = randomState(seed);
            RandomSource pick = new XoroshiroRandomSource(seed ^ 0x5eedL);
            List<int[]> points = new ArrayList<>();
            points.add(new int[]{0, 0, 0});
            points.add(new int[]{0, 64, 0});
            points.add(new int[]{-1, minY, -1});
            points.add(new int[]{15, minY + levelHeight - 1, 15});
            points.add(new int[]{29999000, 70, -29999000});
            points.add(new int[]{-29999984, minY + 34, 29999984});
            for (int i = 0; i < 40; i++) {
               int range = i < 20 ? 2000 : 2000000;
               points.add(new int[]{pick.nextInt(range * 2) - range, pick.nextInt(levelHeight) + minY, pick.nextInt(range * 2) - range});
            }
            Map<String, DensityFunction> wanted = new LinkedHashMap<>();
            for (Holder.Reference<DensityFunction> holder : list) {
               String name = holder.key().identifier().toString();
               boolean own = end ? name.startsWith("minecraft:end/") : nether ? name.startsWith("minecraft:nether/") : name.startsWith("minecraft:overworld/");
               if (own || (!end && !name.substring(10).contains("/"))) wanted.put(name, holder.value());
            }
            if (end) {
               wanted.put("router:final_density", function("router:final_density"));
               for (int x = -1320; x <= 1320; x += 7) points.add(new int[]{x, 64, 15});
            }
            if (nether) {
               for (String name : new String[]{"router:final_density", "router:temperature", "router:vegetation"}) wanted.put(name, function(name));
            }
            for (Map.Entry<String, DensityFunction> entry : wanted.entrySet()) {
               for (int[] p : points) {
                  float v = state.sampleBlockValueUncached(entry.getValue(), p[0], p[1], p[2]);
                  w.println("density " + seed + " " + entry.getKey() + " " + p[0] + " " + p[1] + " " + p[2] + " : " + hex(v));
               }
            }
         }
      }
   }

   /** Whole-chunk volume samples of the router's functions, through a fresh caching context each. */
   static void volumes(final Path out) throws Exception {
      String[] names = nether ? new String[]{"router:final_density", "minecraft:nether/base_3d_noise"} : new String[]{
         "minecraft:overworld/final_density", "minecraft:overworld/depth", "minecraft:overworld/sloped_cheese", "minecraft:overworld/caves/entrances",
         "minecraft:overworld/preliminary_surface_level", "minecraft:overworld/chunk_surface_level", "minecraft:overworld/ore_vein/copper_density"
      };
      long[][] spots = {{0L, 0, 0}, {42L, -3, 7}, {-4172144997902289642L, 1000, -2000}, {42L, 1874999, -1874999}};
      try (PrintWriter index = new PrintWriter(Files.newBufferedWriter(out.resolve("volumes.txt")))) {
         int n = 0;
         for (long[] spot : spots) {
            RandomState state = randomState(spot[0]);
            for (String name : names) {
               DensityVolume volume = new DensityVolume(16, noiseHeight, 16, (int)spot[1] * 16, noiseMinY, (int)spot[2] * 16);
               DensitySampler.Bound bound = state.samplersWithContext(SamplerContext.builder().enableCaches().build()).get(function(name));
               String file = "volume_" + n++ + ".bin";
               try (ScopedDensityBuffer buffer = bound.sampleVolume(volume);
                    DataOutputStream d = new DataOutputStream(new BufferedOutputStream(new FileOutputStream(out.resolve(file).toFile())))) {
                  for (int z = volume.minBlockZ(); z <= volume.maxBlockZ(); z++) {
                     for (int x = volume.minBlockX(); x <= volume.maxBlockX(); x++) {
                        for (int y = volume.minBlockY(); y <= volume.maxBlockY(); y++) {
                           d.writeInt(Float.floatToRawIntBits(buffer.get(volume.indexOfBlock(x, y, z))));
                        }
                     }
                  }
               }
               index.println("volume " + spot[0] + " " + name + " " + spot[1] + " " + spot[2] + " : " + file);
            }
         }
      }
   }

   // ---------------------------------------------------------------- chunks

   record Pick(long seed, int x, int z, String tag) {
   }

   static final String[] END_WANTED = {"the_end", "end_highlands", "end_midlands", "end_barrens", "small_end_islands"};
   static final String[] NETHER_WANTED = {"nether_wastes", "soul_sand_valley", "crimson_forest", "warped_forest", "basalt_deltas"};

   static final String[] WANTED = {
      "ocean", "deep_ocean", "warm_ocean", "frozen_ocean", "deep_frozen_ocean", "cold_ocean", "lukewarm_ocean", "badlands", "eroded_badlands",
      "wooded_badlands", "frozen_peaks", "jagged_peaks", "stony_peaks", "snowy_slopes", "grove", "meadow", "swamp", "mangrove_swamp", "desert",
      "ice_spikes", "snowy_plains", "mushroom_fields", "windswept_gravelly_hills", "windswept_hills", "windswept_savanna", "old_growth_pine_taiga",
      "old_growth_spruce_taiga", "stony_shore", "beach", "snowy_beach", "river", "frozen_river", "jungle", "bamboo_jungle", "savanna_plateau",
      "dripstone_caves", "lush_caves", "deep_dark", "plains", "forest", "taiga", "dark_forest", "cherry_grove", "pale_garden", "sunflower_plains"
   };

   /** One chunk per interesting biome, found by scanning the climate on a coarse grid. */
   static List<Pick> biomePicks(final long seed) {
      RandomState state = randomState(seed);
      NoiseBiomeResolver resolver = generator.getBiomeSource().createUncachedResolver(state);
      Map<String, Pick> found = new LinkedHashMap<>();
      Set<String> want = new HashSet<>(List.of(end ? END_WANTED : nether ? NETHER_WANTED : WANTED));
      outer:
      for (int radius = 0; radius <= 160; radius++) {
         for (int dx = -radius; dx <= radius; dx++) {
            for (int dz = -radius; dz <= radius; dz++) {
               if (Math.max(Math.abs(dx), Math.abs(dz)) != radius) continue;
               int cx = dx * 6, cz = dz * 6;
               for (int qy : new int[]{QuartPos.fromBlock(70), QuartPos.fromBlock(nether ? 20 : -30), QuartPos.fromBlock(120)}) {
                  Holder<Biome> biome = resolver.getNoiseBiome(QuartPos.fromBlock(cx * 16 + 8), qy, QuartPos.fromBlock(cz * 16 + 8));
                  String name = biome.unwrapKey().orElseThrow().identifier().getPath();
                  if (want.contains(name) && !found.containsKey(name)) {
                     found.put(name, new Pick(seed, cx, cz, name));
                     if (found.size() == want.size()) break outer;
                  }
               }
            }
         }
      }
      System.err.println("seed " + seed + " found " + found.keySet());
      return new ArrayList<>(found.values());
   }

   /** A wider sweep for occasional runs: more seeds, extreme ones included, and far chunks. */
   static List<Pick> widePicks() {
      List<Pick> picks = new ArrayList<>();
      int[][] fixed = {{0, 0}, {-1, -1}, {1874999, 1874999}, {-1875000, -1875000}, {62500, -62500}};
      for (long seed : new long[]{1L, -1L, 1234567890123456789L, -2401053089416384318L, Long.MIN_VALUE, Long.MAX_VALUE}) {
         for (int[] c : fixed) picks.add(new Pick(seed, c[0], c[1], "fixed"));
         java.util.Random random = new java.util.Random(seed);
         for (int i = 0; i < 6; i++) {
            picks.add(new Pick(seed, random.nextInt(2_000_001) - 1_000_000, random.nextInt(2_000_001) - 1_000_000, "far"));
         }
      }
      for (long seed : new long[]{1L, -1L}) picks.addAll(biomePicks(seed));
      return picks;
   }

   static List<Pick> pickChunks() {
      List<Pick> picks = new ArrayList<>();
      int[][] fixed = {
         {0, 0}, {-1, -1}, {0, -1}, {-1, 0}, {1, 0}, {5, 7}, {-13, 22}, {100, -100}, {-2000, 3000}, {62500, -62500}, {1874999, 1874999},
         {-1875000, -1875000}, {1874998, -3}, {7, -1874990}
      };
      for (long seed : new long[]{0L, 42L, -4172144997902289642L, 8091867987493326313L}) {
         for (int[] c : fixed) picks.add(new Pick(seed, c[0], c[1], "fixed"));
      }
      for (long seed : new long[]{42L, -4172144997902289642L}) picks.addAll(biomePicks(seed));
      return picks;
   }

   static ProtoChunk biomeChunk(final RandomState state, final ChunkPos pos) throws Exception {
      ProtoChunk chunk = new ProtoChunk(pos, UpgradeData.EMPTY, HEIGHT, containerFactory, null);
      // A fresh thread, so the biome search starts without a remembered previous result.
      Throwable[] error = new Throwable[1];
      Thread thread = new Thread(() -> {
         try {
            generator.createNoiseBiomes(state, Blender.empty(), chunk, containerFactory).join();
         } catch (Throwable t) {
            error[0] = t;
         }
      });
      thread.start();
      thread.join();
      if (error[0] != null) throw new RuntimeException(error[0]);
      chunk.setPersistedStatus(net.minecraft.world.level.chunk.status.ChunkStatus.NOISE_BIOMES);
      return chunk;
   }

   static void writeBlocks(final DataOutputStream d, final ProtoChunk chunk) throws IOException {
      BlockPos.MutableBlockPos pos = new BlockPos.MutableBlockPos();
      ChunkPos chunkPos = chunk.getPos();
      for (int y = minY; y < minY + levelHeight; y++) {
         for (int z = 0; z < 16; z++) {
            for (int x = 0; x < 16; x++) {
               BlockState blockState = chunk.getBlockState(pos.set(chunkPos.getMinBlockX() + x, y, chunkPos.getMinBlockZ() + z));
               d.writeShort(Block.getId(blockState));
            }
         }
      }
   }

   static void chunks(final Path out, final List<Pick> picks) throws Exception {
      Files.writeString(out.resolve("biomes.txt"), String.join("\n", biomeNames) + "\n");
      Map<Long, RandomState> states = new HashMap<>();
      boolean adhoc = picks.size() == 1 && picks.get(0).tag().equals("adhoc");
      try (PrintWriter index = adhoc ? new PrintWriter(System.out) : new PrintWriter(Files.newBufferedWriter(out.resolve("chunks.txt")))) {
         for (Pick pick : picks) {
            RandomState state = states.computeIfAbsent(pick.seed(), Harness::randomState);
            Map<Long, ProtoChunk> region = new HashMap<>();
            for (int dz = -1; dz <= 1; dz++) {
               for (int dx = -1; dx <= 1; dx++) {
                  ChunkPos pos = new ChunkPos(pick.x() + dx, pick.z() + dz);
                  region.put(pos.pack(), biomeChunk(state, pos));
               }
            }
            ProtoChunk chunk = region.get(ChunkPos.pack(pick.x(), pick.z()));
            String file = "chunk_" + pick.seed() + "_" + pick.x() + "_" + pick.z() + ".bin";
            try (DataOutputStream d = new DataOutputStream(new BufferedOutputStream(new FileOutputStream(out.resolve(file).toFile())))) {
               // Biomes: per section, 64 quart cells in y, z, x order.
               for (int qy = minY >> 2; qy < (minY + levelHeight) >> 2; qy++) {
                  for (int qz = 0; qz < 4; qz++) {
                     for (int qx = 0; qx < 4; qx++) {
                        d.writeShort(biomeIds.get(chunk.getNoiseBiomeChunk().getNoiseBiome(qx, qy, qz)));
                     }
                  }
               }

               NoiseBiomeResolver regionBiomes = (qx, qy, qz) -> region.get(ChunkPos.pack(qx >> 2, qz >> 2)).getNoiseBiomeChunk().getNoiseBiome(qx, qy, qz);
               BiomeManager biomeManager = new BiomeManager(regionBiomes, BiomeManager.obfuscateSeed(pick.seed()));
               generator.createBiomes(biomeManager, state, chunk).join();
               chunk.setPersistedStatus(net.minecraft.world.level.chunk.status.ChunkStatus.BIOMES);
               try (NoiseChunk noiseChunk = noiseChunk(state, chunk)) {
                  // Solid noise cells have no material until the terrain builder fills them.
                  var solid = (end ? Blocks.END_STONE : nether ? Blocks.NETHERRACK : Blocks.STONE).defaultBlockState();
                  var raw = new ProtoChunk(chunk.getPos(), UpgradeData.EMPTY, HEIGHT, containerFactory, null);
                  var cursor = new BlockPos.MutableBlockPos();
                  for (int z = 0; z < 16; z++) {
                     for (int x = 0; x < 16; x++) {
                        var column = noiseChunk.prepareColumn(x, z);
                        for (int i = 0; i < column.sizeY(); i++) {
                           var block = column.isSolid(column.blockY(i)) ? solid : column.getBlockForIndex(i);
                           if (!block.isAir()) raw.setBlockState(cursor.set(x, column.blockY(i), z), block);
                        }
                     }
                  }
                  writeBlocks(d, raw);
                  Heightmap.primeHeightmaps(raw, Set.of(Heightmap.Types.WORLD_SURFACE_WG));
                  for (int z = 0; z < 16; z++) {
                     for (int x = 0; x < 16; x++) d.writeShort(raw.getHeight(Heightmap.Types.WORLD_SURFACE_WG, x, z));
                  }
                  fill(state, chunk, noiseChunk);
                  writeBlocks(d, chunk);
                  if (end) {
                     for (int y = 0; y < levelHeight; y++) {
                        for (int z = 0; z < 16; z++) {
                           for (int x = 0; x < 16; x++) {
                              d.writeShort(biomeIds.get(chunk.getBiome(cursor.set(x, y, z))));
                           }
                        }
                     }
                  }
               }
            }
            index.println("chunk " + pick.seed() + " " + pick.x() + " " + pick.z() + " " + pick.tag() + " : " + file);
            index.flush();
         }
      }
   }

   /**
    * What carvers get from the terrain stage, on finished chunks: the aquifer's answer at density zero for
    * scattered blocks, then, after some columns are dug down from the top, the material rules' top block for
    * scattered blocks near the surface, under fluid or not.
    */
   static void carving(final Path out) throws Exception {
      List<Pick> picks = new ArrayList<>();
      for (long seed : new long[]{0L, -4172144997902289642L}) {
         picks.add(new Pick(seed, 0, 0, "fixed"));
         picks.add(new Pick(seed, -13, 22, "fixed"));
      }
      picks.addAll(biomePicks(42L));
      Map<Long, RandomState> states = new HashMap<>();
      try (PrintWriter w = new PrintWriter(Files.newBufferedWriter(out.resolve("carving.txt")))) {
         for (Pick pick : picks) {
            RandomState state = states.computeIfAbsent(pick.seed(), Harness::randomState);
            Map<Long, ProtoChunk> region = new HashMap<>();
            for (int dz = -1; dz <= 1; dz++) {
               for (int dx = -1; dx <= 1; dx++) {
                  ChunkPos pos = new ChunkPos(pick.x() + dx, pick.z() + dz);
                  region.put(pos.pack(), biomeChunk(state, pos));
               }
            }
            ProtoChunk chunk = region.get(ChunkPos.pack(pick.x(), pick.z()));
            NoiseBiomeResolver regionBiomes = (qx, qy, qz) -> region.get(ChunkPos.pack(qx >> 2, qz >> 2)).getNoiseBiomeChunk().getNoiseBiome(qx, qy, qz);
            BiomeManager biomeManager = new BiomeManager(regionBiomes, BiomeManager.obfuscateSeed(pick.seed()));
            generator.createBiomes(biomeManager, state, chunk).join();
            chunk.setPersistedStatus(net.minecraft.world.level.chunk.status.ChunkStatus.BIOMES);
            int minX = chunk.getPos().getMinBlockX(), minZ = chunk.getPos().getMinBlockZ();
            try (NoiseChunk noiseChunk = noiseChunk(state, chunk)) {
               fill(state, chunk, noiseChunk);
               var context = new MaterialRuleContext(state.materialSystem(), state, noiseChunk.volume(),
                  noiseChunk.cachingSamplers(), chunk, chunk.collectBiomesInPalette(new HashSet<>()));
               var topMaterial = settings.value().materialRule().value().compile(context);
               w.println("chunk " + pick.seed() + " " + pick.x() + " " + pick.z() + " " + pick.tag());
               java.util.Random random = new java.util.Random(pick.seed() * 31 + pick.x() * 7919L + pick.z());
               for (int i = 0; i < 150; i++) {
                  int x = minX + random.nextInt(16), y = random.nextInt(384) - 64, z = minZ + random.nextInt(16);
                  BlockState b = noiseChunk.aquifer().computeSubstance(x, y, z, 0.0);
                  w.println("open " + x + " " + y + " " + z + " : " + (b == null ? "solid" : name(b)));
               }
               BlockPos.MutableBlockPos pos = new BlockPos.MutableBlockPos();
               for (int i = 0; i < 40; i++) {
                  int lx = random.nextInt(16), lz = random.nextInt(16), depth = 1 + random.nextInt(12);
                  BlockState air = random.nextInt(3) == 0 ? Blocks.CAVE_AIR.defaultBlockState() : Blocks.AIR.defaultBlockState();
                  int top = chunk.getHeight(Heightmap.Types.WORLD_SURFACE_WG, lx, lz);
                  for (int y = top; y > top - depth; y--) chunk.setBlockState(pos.set(minX + lx, y, minZ + lz), air);
                  w.println("carve " + lx + " " + lz + " " + top + " " + depth + " " + name(air));
               }
               for (int i = 0; i < 300; i++) {
                  int lx = random.nextInt(16), lz = random.nextInt(16);
                  int top = chunk.getHeight(Heightmap.Types.WORLD_SURFACE_WG, lx, lz);
                  int y = random.nextInt(5) == 0 ? random.nextInt(384) - 64 : top - 8 + random.nextInt(10);
                  boolean under = random.nextBoolean();
                  var column = noiseChunk.prepareColumn(lx, lz);
                  context.updateXZ(minX + lx, minZ + lz, column.surfaceGradientX(), column.surfaceGradientZ());
                  context.updateY(1, 1, under ? y + 1 : Integer.MIN_VALUE, y);
                  BlockState found = topMaterial.tryApply(minX + lx, y, minZ + lz);
                  w.println("top " + (minX + lx) + " " + y + " " + (minZ + lz) + " " + under + " : " + (found == null ? "none" : name(found)));
               }
            }
         }
      }
   }

   static String name(final BlockState b) {
      return net.minecraft.core.registries.BuiltInRegistries.BLOCK.getKey(b.getBlock()).toString();
   }

   /** Isolate the two surface extensions on columns with chosen rock and water heights. */
   static void columns(final Path out) throws IOException {
      var biomes = registries.lookupOrThrow(Registries.BIOME);
      java.util.Random points = new java.util.Random(842);
      try (PrintWriter w = new PrintWriter(Files.newBufferedWriter(out.resolve("columns.txt")))) {
         for (long seed : SEEDS) {
            var state = randomState(seed);
            for (int i = 0; i < 256; i++) {
               int x = points.nextInt(60_000_001) - 30_000_000, z = points.nextInt(60_000_001) - 30_000_000;
               int floor = points.nextInt(160) - 64;
               int top = i % 4 == 0 ? floor : Math.max(floor, settings.value().seaLevel());
               int lowest = points.nextInt(144) - 64;
               var biome = biomes.getOrThrow(i % 2 == 0 ? Biomes.FROZEN_OCEAN : Biomes.DEEP_FROZEN_OCEAN);
               writeBadlandsColumn(w, state, seed, x, z, floor, top);
               writeIcebergColumn(w, state, seed, x, z, floor, top, lowest, biome);
            }
         }
         var state = randomState(42L);
         // The last two columns are limited by the surface noise.
         for (int[] point : new int[][]{
            {5851, 3512}, {7203, 3625}, {1012, 3670}, {6589, 3983}, {5000, 4279}, {6462, 1478}, {2424, 2389}
         }) {
            writeBadlandsColumn(w, state, 42L, point[0], point[1], 60, 60);
         }
         var biome = biomes.getOrThrow(Biomes.DEEP_FROZEN_OCEAN);
         for (int[] point : new int[][]{{6286, 4864}, {4201, 6866}, {455, 7104}}) {
            writeIcebergColumn(w, state, 42L, point[0], point[1], 40, 63, 30, biome);
         }
         for (int[] point : new int[][]{{3057, 271}, {3065, 275}, {3066, 275}, {-105781, -801380}}) {
            writeIcebergColumn(w, state, 42L, point[0], point[1], -40, 63, -50, biome);
         }
      }
   }

   /** Dump a rectangular grid on one of the synthetic columns used above. */
   static void scanColumns(final Path out, final String[] args) throws IOException {
      long seed = Long.parseLong(args[2]);
      String shape = args[3];
      int x0 = Integer.parseInt(args[4]), z0 = Integer.parseInt(args[5]);
      int width = Integer.parseInt(args[6]), depth = Integer.parseInt(args[7]);
      if (width < 1 || depth < 1) throw new IllegalArgumentException("scan dimensions must be positive");
      if (!Set.of("badlands", "iceberg", "deep-iceberg").contains(shape))
         throw new IllegalArgumentException("unknown column shape: " + shape);

      var state = randomState(seed);
      var biome = registries.lookupOrThrow(Registries.BIOME).getOrThrow(Biomes.DEEP_FROZEN_OCEAN);
      try (PrintWriter w = new PrintWriter(Files.newBufferedWriter(out.resolve("columns.txt")))) {
         for (int dz = 0; dz < depth; dz++) {
            for (int dx = 0; dx < width; dx++) {
               int x = x0 + dx, z = z0 + dz;
               switch (shape) {
                  case "badlands" -> writeBadlandsColumn(w, state, seed, x, z, 60, 60);
                  case "iceberg" -> writeIcebergColumn(w, state, seed, x, z, 40, 63, 30, biome);
                  case "deep-iceberg" -> writeIcebergColumn(w, state, seed, x, z, -40, 63, -50, biome);
               }
            }
         }
      }
   }

   static void writeBadlandsColumn(final PrintWriter w, final RandomState state, final long seed,
                                   final int x, final int z, final int floor, final int top) {
      var ground = new NoiseColumn(noiseMinY, noiseHeight);
      for (int y = noiseMinY; y < floor; y++) ground.setSolid(y);
      for (int y = floor; y < top; y++) ground.setFluid(y, Blocks.WATER.defaultBlockState());
      state.materialSystem().surfaceExtensions().extendErodedBadlands(ground, x, z);
      w.println("badlands " + seed + " " + x + " " + z + " " + floor + " " + top + " : " + (ground.topBlockY() + 1));
   }

   static void writeIcebergColumn(final PrintWriter w, final RandomState state, final long seed,
                                  final int x, final int z, final int floor, final int top,
                                  final int lowest, final Holder.Reference<Biome> biome) {
      var writes = new java.util.TreeMap<Integer, BlockState>();
      BlockColumn column = new BlockColumn() {
         public BlockState getBlock(int y) {
            return writes.getOrDefault(y, (y < floor ? Blocks.STONE : y < top ? Blocks.WATER : Blocks.AIR).defaultBlockState());
         }

         public void setBlock(int y, BlockState block) {
            writes.put(y, block);
         }
      };
      state.materialSystem().surfaceExtensions().extendFrozenOcean(lowest, biome.value(), column, x, z, top);
      w.print("iceberg " + seed + " " + x + " " + z + " " + floor + " " + top + " " + lowest + " " + biome.key().identifier() + " :");
      writes.forEach((y, block) -> w.print(" " + y + "=" + name(block)));
      w.println();
   }

   /** Read the picker at both sides of the lava cutoff with several sea levels. */
   static void fluids(final Path out, BiomeSource biomeSource) throws Exception {
      var config = settings.value();
      try (PrintWriter w = new PrintWriter(Files.newBufferedWriter(out.resolve("fluids.txt")))) {
         for (int sea : new int[]{config.seaLevel(), -203, -55, -54, -53}) {
            var custom = new NoiseGeneratorSettings(config.noiseSettings(), config.defaultFluid(), config.noiseRouter(),
               config.materialRule(), config.spawnTarget(), sea, config.disableMobGeneration(), config.aquifers(),
               config.useLegacyRandomSource(), config.debugFunctions());
            var picker = fluidPicker(sea == config.seaLevel() ? generator : new NoiseBasedChunkGenerator(biomeSource, Holder.direct(custom)));
            for (int y = -210; y <= 80; y++) {
               for (int x : new int[]{0, 25_000_000}) {
                  var fluid = picker.computeFluid(x, y, -x);
                  w.println(sea + " " + x + " " + y + " " + -x + " : " + fluid.fluidLevel() + " " + name(fluid.fluidType()));
               }
            }
         }
      }
   }

   static NoiseChunk noiseChunk(RandomState state, ProtoChunk chunk) throws Exception {
      var volume = new DensityVolume(16, noiseHeight, 16, chunk.getPos().getMinBlockX(), noiseMinY, chunk.getPos().getMinBlockZ());
      var config = settings.value();
      return new NoiseChunk(state, volume, ContextMap.EMPTY, config.noiseRouter().finalDensity(),
         config.aquifers().orElse(null), fluidPicker(generator));
   }

   static void fill(RandomState state, ProtoChunk chunk, NoiseChunk noise) {
      var terrain = new ChunkTerrainBuilder(state, noise.cachingSamplers(), noise.volume(),
         settings.value().materialRule().value(), chunk, chunk.collectBiomesInPalette(new HashSet<>()));
      terrain.fillChunk(chunk, noise, new CarvingMask(noiseMinY, noiseMinY + noiseHeight - 1));
      Heightmap.primeHeightmaps(chunk, Set.of(Heightmap.Types.WORLD_SURFACE_WG));
   }

   /** The fluid picker vanilla's own generator built for these settings, read from it reflectively. */
   static Aquifer.FluidPicker fluidPicker(NoiseBasedChunkGenerator generator) throws Exception {
      java.lang.reflect.Field field = NoiseBasedChunkGenerator.class.getDeclaredField("globalFluidPicker");
      field.setAccessible(true);
      @SuppressWarnings("unchecked")
      java.util.function.Supplier<Aquifer.FluidPicker> picker = (java.util.function.Supplier<Aquifer.FluidPicker>)field.get(generator);
      return picker.get();
   }
}
