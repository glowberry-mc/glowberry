import java.lang.reflect.Field;
import java.util.ArrayList;
import java.util.Comparator;
import java.util.HashMap;
import java.util.List;
import java.util.Map;
import java.util.function.Supplier;
import net.minecraft.SharedConstants;
import net.minecraft.core.Holder;
import net.minecraft.core.HolderLookup;
import net.minecraft.core.registries.Registries;
import net.minecraft.data.registries.VanillaRegistries;
import net.minecraft.resources.Identifier;
import net.minecraft.resources.ResourceKey;
import net.minecraft.server.Bootstrap;
import net.minecraft.util.RandomSource;
import net.minecraft.world.level.ChunkPos;
import net.minecraft.world.level.LevelHeightAccessor;
import net.minecraft.world.level.biome.FeatureSorter;
import net.minecraft.world.level.biome.MultiNoiseBiomeSource;
import net.minecraft.world.level.biome.MultiNoiseBiomeSourceParameterLists;
import net.minecraft.world.level.chunk.CarverOutput;
import net.minecraft.world.level.chunk.ChunkGenerator;
import net.minecraft.world.level.chunk.status.ChunkPyramid;
import net.minecraft.world.level.chunk.status.ChunkStatus;
import net.minecraft.world.level.chunk.status.ChunkStep;
import net.minecraft.world.level.levelgen.LegacyRandomSource;
import net.minecraft.world.level.levelgen.NoiseBasedChunkGenerator;
import net.minecraft.world.level.levelgen.NoiseGeneratorSettings;
import net.minecraft.world.level.levelgen.PositionalRandomFactory;
import net.minecraft.world.level.levelgen.WorldGenerationContext;
import net.minecraft.world.level.levelgen.WorldgenRandom;
import net.minecraft.world.level.levelgen.XoroshiroRandomSource;
import net.minecraft.world.level.levelgen.carver.WorldCarver;
import net.minecraft.world.level.levelgen.placement.PlacedFeature;

/**
 * Asks vanilla's decoration questions through inputs and outputs only, for the
 */
public final class FeatureProbe {
   static HolderLookup.Provider registries;
   static NoiseBasedChunkGenerator generator;
   static final LevelHeightAccessor HEIGHT = LevelHeightAccessor.create(-64, 384);

   public static void main(final String[] args) throws Exception {
      SharedConstants.tryDetectVersion();
      Bootstrap.bootStrap();
      registries = VanillaRegistries.createWorldLookup();
      Holder<NoiseGeneratorSettings> settings = registries.lookupOrThrow(Registries.NOISE_SETTINGS).getOrThrow(NoiseGeneratorSettings.OVERWORLD);
      MultiNoiseBiomeSource biomeSource = MultiNoiseBiomeSource.createFromPreset(
         registries.lookupOrThrow(Registries.MULTI_NOISE_BIOME_SOURCE_PARAMETER_LIST).getOrThrow(MultiNoiseBiomeSourceParameterLists.OVERWORLD)
      );
      generator = new NoiseBasedChunkGenerator(biomeSource, settings);
      switch (args[0]) {
         case "pyramid" -> pyramid();
         case "seeds" -> seeds();
         case "order" -> order();
         case "carver" -> carver(args[1], Long.parseLong(args[2]), Integer.parseInt(args[3]), Integer.parseInt(args[4]), Integer.parseInt(args[5]), Integer.parseInt(args[6]));
         case "ellipsoids" -> ellipsoids();
         case "mth" -> mth();
         case "providers" -> providers(args[1]);
         case "carvers" -> carvers(args[1], Long.parseLong(args[2]), Integer.parseInt(args[3]), Integer.parseInt(args[4]));
         default -> throw new IllegalArgumentException(args[0]);
      }
   }

   // ------------------------------------------------------------ the stages

   static void pyramid() {
      for (ChunkStep step : ChunkPyramid.GENERATION_PYRAMID.steps()) {
         StringBuilder sb = new StringBuilder(step.targetStatus().getName());
         sb.append(" write_radius ").append(step.blockStateWriteRadius());
         sb.append(" direct ").append(step.directDependencies().asList().stream().map(ChunkStatus::getName).toList());
         sb.append(" accumulated ").append(step.accumulatedDependencies().asList().stream().map(ChunkStatus::getName).toList());
         sb.append(" heightmaps_after ").append(step.targetStatus().heightmapsAfter());
         System.out.println(sb);
      }
   }

   // ---------------------------------------------------------------- seeds

   static void seeds() {
      long[] worldSeeds = {0L, 42L, -4172144997902289642L};
      int[][] chunks = {{0, 0}, {1, -1}, {-3, 7}, {100, -100}, {-1875000, 1874999}};
      for (String inner : new String[]{"xoroshiro", "legacy"}) {
         for (long seed : worldSeeds) {
            for (int[] c : chunks) {
               WorldgenRandom r = new WorldgenRandom(inner.equals("legacy") ? new LegacyRandomSource(0) : new XoroshiroRandomSource(0));
               long decoration = r.setDecorationSeed(seed, c[0] * 16, c[1] * 16);
               System.out.println(inner + " decoration " + seed + " " + c[0] * 16 + " " + c[1] * 16 + " : " + decoration + " " + r.nextLong());
               for (int[] f : new int[][]{{0, 0}, {3, 2}, {17, 9}}) {
                  r.setFeatureSeed(decoration, f[0], f[1]);
                  System.out.println(inner + " feature " + decoration + " " + f[0] + " " + f[1] + " : " + r.nextLong() + " " + r.nextInt(16) + " " + r.nextFloat() + " " + r.nextDouble());
               }
               r.setLargeFeatureSeed(seed, c[0], c[1]);
               System.out.println(inner + " large " + seed + " " + c[0] + " " + c[1] + " : " + r.nextLong() + " " + r.nextInt(16) + " " + r.nextFloat() + " " + r.nextDouble());
            }
         }
      }
   }

   // ------------------------------------------------------- feature order

   @SuppressWarnings("unchecked")
   static void order() throws Exception {
      Field field = ChunkGenerator.class.getDeclaredField("featuresPerStep");
      field.setAccessible(true);
      List<FeatureSorter.StepFeatureData> steps = ((Supplier<List<FeatureSorter.StepFeatureData>>)field.get(generator)).get();
      Map<PlacedFeature, String> names = new HashMap<>();
      registries.lookupOrThrow(Registries.PLACED_FEATURE).listElements().forEach(h -> names.put(h.value(), h.key().identifier().toString()));
      for (int step = 0; step < steps.size(); step++) {
         FeatureSorter.StepFeatureData data = steps.get(step);
         for (PlacedFeature feature : data.features()) {
            System.out.println(step + " " + data.indexMapping().applyAsInt(feature) + " " + names.getOrDefault(feature, "?"));
         }
      }
   }

   // ------------------------------------------------------------- carvers

   /** A random source that prints every draw, so a trace shows what an algorithm asks for. */
   static final class Recording implements RandomSource {
      final RandomSource inner;
      final StringBuilder log;

      Recording(final RandomSource inner, final StringBuilder log) {
         this.inner = inner;
         this.log = log;
      }

      public RandomSource fork() { log.append("fork\n"); return inner.fork(); }
      public PositionalRandomFactory forkPositional() { log.append("forkPositional\n"); return inner.forkPositional(); }
      public void setSeed(long seed) { log.append("setSeed ").append(seed).append('\n'); inner.setSeed(seed); }
      public int nextInt() { int v = inner.nextInt(); log.append("int ").append(v).append('\n'); return v; }
      public int nextInt(int bound) { int v = inner.nextInt(bound); log.append("int(").append(bound).append(") ").append(v).append('\n'); return v; }
      public long nextLong() { long v = inner.nextLong(); log.append("long ").append(v).append('\n'); return v; }
      public boolean nextBoolean() { boolean v = inner.nextBoolean(); log.append("bool ").append(v).append('\n'); return v; }
      public float nextFloat() { float v = inner.nextFloat(); log.append("float ").append(v).append('\n'); return v; }
      public double nextDouble() { double v = inner.nextDouble(); log.append("double ").append(v).append('\n'); return v; }
      public double nextGaussian() { double v = inner.nextGaussian(); log.append("gaussian ").append(v).append('\n'); return v; }
   }

   /** Runs one carver from origin chunk `ox oz` into chunk `tx tz` with a large-feature seed of `seed`. */
   static void carver(final String name, final long seed, final int ox, final int oz, final int tx, final int tz) {
      WorldCarver carver = registries.lookupOrThrow(Registries.CARVER)
         .getOrThrow(ResourceKey.create(Registries.CARVER, Identifier.parse(name))).value();
      StringBuilder log = new StringBuilder();
      WorldgenRandom base = new WorldgenRandom(new LegacyRandomSource(0));
      base.setLargeFeatureSeed(seed, ox, oz);
      Recording random = new Recording(base, log);
      boolean start = carver.isStartChunk(random);
      log.append("start ").append(start).append('\n');
      if (start) {
         WorldGenerationContext context = new WorldGenerationContext(generator, HEIGHT);
         CarverOutput output = new CarverOutput() {
            public void carve(int x, int y, int z) { log.append("carve ").append(x).append(' ').append(y).append(' ').append(z).append('\n'); }
            public int minY() { return -64; }
            public int maxY() { return 319; }
         };
         boolean any = carver.carve(context, random, new ChunkPos(tx, tz), new ChunkPos(ox, oz), output);
         log.append("result ").append(any).append('\n');
      }
      System.out.print(log);
   }

   /** The cells the shared ellipsoid helper hands out, for random shapes around one chunk, with nothing skipped. */
   static void ellipsoids() {
      RandomSource pick = new XoroshiroRandomSource(7);
      for (int i = 0; i < 300; i++) {
         ChunkPos chunk = new ChunkPos(pick.nextInt(9) - 4, pick.nextInt(9) - 4);
         double x = chunk.getMinBlockX() + pick.nextDouble() * 48 - 16;
         double y = pick.nextDouble() * 400 - 80;
         double z = chunk.getMinBlockZ() + pick.nextDouble() * 48 - 16;
         double hr = pick.nextDouble() * 8;
         double vr = pick.nextDouble() * 8;
         StringBuilder sb = new StringBuilder("ellipsoid " + chunk.x() + " " + chunk.z() + " " + x + " " + y + " " + z + " " + hr + " " + vr + " :");
         CarverOutput output = new CarverOutput() {
            public void carve(int cx, int cy, int cz) { sb.append(' ').append(cx).append(',').append(cy).append(',').append(cz); }
            public int minY() { return -64; }
            public int maxY() { return 319; }
         };
         WorldCarver.carveEllipsoid(chunk, x, y, z, hr, vr, output, (dx, dy, dz, by) -> dx * dx + dy * dy + dz * dz >= 1.0);
         System.out.println(sb);
         boolean reach = WorldCarver.canReach(chunk, x, z, pick.nextInt(50), 50 + pick.nextInt(60), (float)hr);
         System.out.println("reach " + chunk.x() + " " + chunk.z() + " " + x + " " + z + " : " + reach);
      }
   }

   /**
    * Every chunk around the origin out to `radius` that starts the carver for world seed `seed`, seeded as a
    * large feature, and the cells it carves in each chunk it reaches.
    */
   static void carvers(final String name, final long seed, final int radius, final int limit) {
      WorldCarver carver = registries.lookupOrThrow(Registries.CARVER)
         .getOrThrow(ResourceKey.create(Registries.CARVER, Identifier.parse(name))).value();
      WorldGenerationContext context = new WorldGenerationContext(generator, HEIGHT);
      int found = 0;
      for (int ox = -radius; ox <= radius && found < limit; ox++) {
         for (int oz = -radius; oz <= radius && found < limit; oz++) {
            WorldgenRandom random = new WorldgenRandom(new LegacyRandomSource(0));
            random.setLargeFeatureSeed(seed, ox, oz);
            if (!carver.isStartChunk(random)) continue;
            found++;
            int reach = 9;
            if (found == 1) System.out.println("range " + carver.getRange());
            for (int tx = ox - reach; tx <= ox + reach; tx++) {
               for (int tz = oz - reach; tz <= oz + reach; tz++) {
                  random.setLargeFeatureSeed(seed, ox, oz);
                  carver.isStartChunk(random);
                  StringBuilder sb = new StringBuilder("carve " + name + " " + seed + " " + ox + " " + oz + " " + tx + " " + tz + " :");
                  int before = sb.length();
                  CarverOutput output = new CarverOutput() {
                     public void carve(int cx, int cy, int cz) { sb.append(' ').append(cx).append(',').append(cy).append(',').append(cz); }
                     public int minY() { return -64; }
                     public int maxY() { return 319; }
                  };
                  carver.carve(context, random, new ChunkPos(tx, tz), new ChunkPos(ox, oz), output);
                  if (sb.length() > before) System.out.println(sb);
               }
            }
         }
      }
   }

   /** The table-driven sine and cosine, at awkward arguments. */
   static void mth() {
      RandomSource pick = new XoroshiroRandomSource(11);
      for (int i = 0; i < 3000; i++) {
         double x = switch (i % 3) {
            case 0 -> (pick.nextDouble() - 0.5) * 20;
            case 1 -> (double)((pick.nextFloat() - 0.5F) * 7F);
            default -> (pick.nextDouble() - 0.5) * 2e6;
         };
         System.out.println("trig " + Double.doubleToRawLongBits(x) + " : " + Float.floatToRawIntBits(net.minecraft.util.Mth.sin(x)) + " " + Float.floatToRawIntBits(net.minecraft.util.Mth.cos(x)));
      }
   }

   /**
    * Samples each provider given as JSON, one per line of the file, through a recording random: the draws it
    * makes and the value it returns.
    */
   static void providers(final String file) throws Exception {
      com.mojang.serialization.DynamicOps<com.google.gson.JsonElement> ops = registries.createSerializationContext(com.mojang.serialization.JsonOps.INSTANCE);
      WorldGenerationContext context = new WorldGenerationContext(generator, HEIGHT);
      for (String line : java.nio.file.Files.readAllLines(java.nio.file.Path.of(file))) {
         if (line.isBlank()) continue;
         String[] parts = line.split(" ", 2);
         com.google.gson.JsonElement json = com.google.gson.JsonParser.parseString(parts[1]);
         for (int seed = 0; seed < 40; seed++) {
            StringBuilder log = new StringBuilder();
            Recording random = new Recording(new WorldgenRandom(new XoroshiroRandomSource(seed * 7919L + 13)), log);
            String kind = parts[0];
            if (kind.equals("int") && net.minecraft.util.valueproviders.IntProviders.CODEC.parse(ops, json).isError()) kind = "float";
            if (kind.equals("float") && net.minecraft.util.valueproviders.FloatProviders.CODEC.parse(ops, json).isError()) kind = "int";
            String value = switch (kind) {
               case "int" -> String.valueOf(net.minecraft.util.valueproviders.IntProviders.CODEC.parse(ops, json).getOrThrow().sample(random));
               case "float" -> String.valueOf(net.minecraft.util.valueproviders.FloatProviders.CODEC.parse(ops, json).getOrThrow().sample(random));
               case "height" -> String.valueOf(net.minecraft.world.level.levelgen.heightproviders.HeightProvider.CODEC.parse(ops, json).getOrThrow().sample(random, context));
               default -> throw new IllegalArgumentException(parts[0]);
            };
            long after = random.nextLong();
            System.out.println("provider " + kind + " " + json + " " + (seed * 7919L + 13) + " : " + value + " " + after + " | " + log.toString().replace('\n', ';'));
         }
      }
   }
}
