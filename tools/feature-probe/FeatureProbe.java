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
import net.minecraft.world.level.levelgen.VerticalAnchor;
import net.minecraft.world.level.levelgen.WorldgenRandom;
import net.minecraft.world.level.levelgen.XoroshiroRandomSource;
import net.minecraft.world.level.levelgen.carver.WorldCarver;
import net.minecraft.world.level.levelgen.placement.PlacedFeature;

/**
 * Records vanilla carver and feature behaviour for Glowberry's tests.
 * See the README for what each command showed.
 */
public final class FeatureProbe {
   static HolderLookup.Provider registries;
   static net.minecraft.server.packs.resources.ResourceManager resources;
   static NoiseBasedChunkGenerator generator;
   static final LevelHeightAccessor HEIGHT = LevelHeightAccessor.create(-64, 384);

   /** The generator features are handed. Its noise settings decide the sea level and the heights it fills. */
   static void useGenerator(final String noiseSettings) {
      Holder<NoiseGeneratorSettings> settings = registries.lookupOrThrow(Registries.NOISE_SETTINGS)
         .getOrThrow(ResourceKey.create(Registries.NOISE_SETTINGS, Identifier.parse(noiseSettings)));
      var biomeSource = noiseSettings.equals("minecraft:end")
         ? net.minecraft.world.level.biome.TheEndBiomeSource.create(registries.lookupOrThrow(Registries.BIOME))
         : MultiNoiseBiomeSource.createFromPreset(
         registries.lookupOrThrow(Registries.MULTI_NOISE_BIOME_SOURCE_PARAMETER_LIST).getOrThrow(MultiNoiseBiomeSourceParameterLists.OVERWORLD)
      );
      generator = new NoiseBasedChunkGenerator(biomeSource, settings);
   }

   public static void main(final String[] args) throws Exception {
      SharedConstants.tryDetectVersion();
      Bootstrap.bootStrap();
      // Bind the vanilla data pack's tags to the built-in registries, as a server does on start.
      var packs = new ArrayList<net.minecraft.server.packs.PackResources>();
      packs.add(net.minecraft.server.packs.repository.ServerPacksSource.createVanillaPackSource().fullResources());
      var overlay = System.getenv("PROBE_PACK");
      if (overlay != null) {
         var info = new net.minecraft.server.packs.PackLocationInfo("probe", net.minecraft.network.chat.Component.literal("probe"),
            net.minecraft.server.packs.repository.PackSource.DEFAULT, java.util.Optional.empty());
         packs.add(new net.minecraft.server.packs.PathPackResources(info, java.nio.file.Path.of(overlay)));
      }
      resources = new net.minecraft.server.packs.resources.MultiPackResourceManager(
         net.minecraft.server.packs.PackType.SERVER_DATA, packs);
      var builtin = net.minecraft.core.RegistryAccess.fromRegistryOfRegistries(net.minecraft.core.registries.BuiltInRegistries.REGISTRY);
      net.minecraft.tags.TagLoader.loadTagsForExistingRegistries(resources, builtin)
         .forEach(net.minecraft.core.Registry.PendingTags::apply);
      net.minecraft.world.level.block.Block.BLOCK_STATE_REGISTRY.forEach(net.minecraft.world.level.block.state.BlockBehaviour.BlockStateBase::initCache);
      var world = net.minecraft.resources.RegistryDataLoader.load(
         resources, builtin.listRegistries().toList(), net.minecraft.resources.RegistryDataLoader.WORLD_REGISTRIES, Runnable::run).join();
      registries = HolderLookup.Provider.create(java.util.stream.Stream.concat(builtin.listRegistries(), world.listRegistries()));
      useGenerator("minecraft:overworld");
      switch (args[0]) {
         case "debug" -> {
            var stone = net.minecraft.world.level.block.Blocks.STONE.defaultBlockState();
            System.out.println("solid " + stone.isSolid() + " registry " + net.minecraft.world.level.block.Block.BLOCK_STATE_REGISTRY.size());
            stone.initCache();
            System.out.println("solid after " + stone.isSolid());
            System.out.println("ocean " + net.minecraft.world.level.levelgen.Heightmap.Types.OCEAN_FLOOR.isOpaque().test(stone)
               + " surface " + net.minecraft.world.level.levelgen.Heightmap.Types.WORLD_SURFACE.isOpaque().test(stone)
               + " grass " + net.minecraft.world.level.levelgen.Heightmap.Types.OCEAN_FLOOR.isOpaque().test(net.minecraft.world.level.block.Blocks.GRASS_BLOCK.defaultBlockState()));
         }
         case "loot" -> {
            net.minecraft.core.registries.BuiltInRegistries.DATA_COMPONENT_INITIALIZERS.build(registries)
               .forEach(net.minecraft.core.component.DataComponentInitializers.PendingComponents::apply);
            prepareLootServer();
            var lootPath = java.nio.file.Path.of(args[1]);
            var json = com.google.gson.JsonParser.parseString(java.nio.file.Files.readString(lootPath));
            var ops = registries.createSerializationContext(com.mojang.serialization.JsonOps.INSTANCE);
            var table = net.minecraft.world.level.storage.loot.LootTable.DIRECT_CODEC.parse(ops, json).getOrThrow();
            var params = new net.minecraft.world.level.storage.loot.LootParams.Builder(serverLevel())
               .withParameter(net.minecraft.world.level.storage.loot.parameters.LootContextParams.ORIGIN, net.minecraft.world.phys.Vec3.ZERO)
               .create(net.minecraft.world.level.storage.loot.parameters.LootContextParamSets.CHEST);
            for (int i = 2; i < args.length; i++) {
               var chest = new net.minecraft.world.SimpleContainer(27);
               table.fill(chest, params, Long.parseLong(args[i]));
               System.out.println("seed " + args[i]);
               for (int slot = 0; slot < chest.getContainerSize(); slot++) {
                  var item = chest.getItem(slot);
                  if (item.isEmpty()) continue;
                  var nbt = net.minecraft.world.item.ItemStack.CODEC
                     .encodeStart(registries.createSerializationContext(net.minecraft.nbt.NbtOps.INSTANCE), item).getOrThrow();
                  System.out.println(slot + " " + nbt);
               }
            }
         }
         case "places" -> {
            // One experiment per line: terrain | seeds | x y z | biome | placed feature
            for (String line : java.nio.file.Files.readAllLines(java.nio.file.Path.of(args[1]))) {
               if (line.isBlank() || line.startsWith("#")) continue;
               // `generator <noise settings>` switches generator for the experiments after it.
               if (line.startsWith("generator ")) {
                  useGenerator(line.substring(10).trim());
                  continue;
               }
               String[] f = line.split("\\|", 5);
               String[] seeds = f[1].trim().split("\\.\\.");
               String[] at = f[2].trim().split(" ");
               long first = Long.parseLong(seeds[0]);
               long last = seeds.length > 1 ? Long.parseLong(seeds[1]) : first;
               for (long seed = first; seed <= last; seed++) {
                  System.out.println("experiment " + f[4].trim() + " seed " + seed);
                  try {
                     place(f[4].trim(), f[0].trim(), seed, Integer.parseInt(at[0]), Integer.parseInt(at[1]), Integer.parseInt(at[2]), f[3].trim());
                  } catch (RuntimeException e) {
                     System.out.println("failed: " + e);
                  }
               }
            }
         }
         case "simplex" -> simplex();
         case "survival" -> {
            // For each block whose survival depends on the block below: the blocks it survives on.
            var all = new ArrayList<net.minecraft.world.level.block.Block>();
            net.minecraft.core.registries.BuiltInRegistries.BLOCK.forEach(all::add);
            var grounds = new ArrayList<Fake>();
            for (var ground : all) {
               Fake fake = new Fake("air*128," + net.minecraft.core.registries.BuiltInRegistries.BLOCK.getKey(ground), "minecraft:plains", new StringBuilder());
               fake.quiet = true;
               grounds.add(fake);
            }
            var levels = grounds.stream().map(FeatureProbe::fakeLevel).toList();
            var at = new net.minecraft.core.BlockPos(0, 65, 0);
            for (var plant : all) {
               var state = plant.defaultBlockState();
               StringBuilder on = new StringBuilder();
               int count = 0;
               for (int i = 0; i < all.size(); i++) {
                  boolean ok;
                  try { ok = state.canSurvive(levels.get(i), at); } catch (RuntimeException e) { ok = false; }
                  if (ok) { on.append(' ').append(net.minecraft.core.registries.BuiltInRegistries.BLOCK.getKey(all.get(i))); count++; }
               }
               if (count != 0 && count != all.size()) System.out.println("survives " + describe(state) + " " + count + " :" + on);
            }
         }
         case "states" -> {
            // Per block state id: solid, sturdy faces (down, up, north, south, west, east) as bits.
            for (var state : net.minecraft.world.level.block.Block.BLOCK_STATE_REGISTRY) {
               int faces = 0;
               for (var direction : net.minecraft.core.Direction.values()) {
                  if (state.isFaceSturdy(net.minecraft.world.level.EmptyBlockGetter.INSTANCE, net.minecraft.core.BlockPos.ZERO, direction)) faces |= 1 << direction.ordinal();
               }
               System.out.println("state " + net.minecraft.world.level.block.Block.BLOCK_STATE_REGISTRY.getId(state) + " " + state.isSolid() + " " + faces + " " + describe(state));
            }
         }
         case "decorate" -> decorate(args[1], args[2], args[3], Integer.parseInt(args[4]), Integer.parseInt(args[5]));
         case "pyramid" -> pyramid();
         case "seeds" -> seeds();
         case "order" -> {
            if (args.length > 1) useGenerator(args[1]);
            order();
         }
         case "carver" -> carver(args[1], Long.parseLong(args[2]), Integer.parseInt(args[3]), Integer.parseInt(args[4]), Integer.parseInt(args[5]), Integer.parseInt(args[6]));
         case "ellipsoids" -> ellipsoids();
         case "reach" -> reach();
         case "mth" -> mth();
         case "providers" -> providers(args[1]);
         case "carvers" -> carvers(args[1], Long.parseLong(args[2]), Integer.parseInt(args[3]), Integer.parseInt(args[4]));
         case "place" -> {
            String[] seeds = args[3].split("\\.\\.");
            long first = Long.parseLong(seeds[0]);
            long last = seeds.length > 1 ? Long.parseLong(seeds[1]) : first;
            for (long seed = first; seed <= last; seed++) {
               System.out.println("seed " + seed);
               place(args[1], args[2], seed, Integer.parseInt(args[4]), Integer.parseInt(args[5]), Integer.parseInt(args[6]), args.length > 7 ? args[7] : "minecraft:plains");
            }
         }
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
         var context = VerticalAnchor.Context.from(generator, HEIGHT);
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
      for (int i = 0; i < 500; i++) {
         ChunkPos chunk = new ChunkPos(pick.nextInt(9) - 4, pick.nextInt(9) - 4);
         double x = chunk.getMinBlockX() + pick.nextDouble() * 48 - 16;
         // The first 300 span the world; the rest sit by its floor.
         double y = i < 300 ? pick.nextDouble() * 400 - 80 : pick.nextDouble() * 20 - 72;
         double z = chunk.getMinBlockZ() + pick.nextDouble() * 48 - 16;
         double hr = pick.nextDouble() * 8;
         double vr = pick.nextDouble() * 8;
         ellipsoid(chunk, x, y, z, hr, vr);
         int step = pick.nextInt(50);
         int length = 50 + pick.nextInt(60);
         boolean reach = WorldCarver.canReach(chunk, x, z, step, length, (float)hr);
         System.out.println("reach " + chunk.x() + " " + chunk.z() + " " + x + " " + z + " " + step + " " + length + " " + (float)hr + " : " + reach);
      }
      // Zero radii, centred on a column, a cell's floor or neither, and inside, on and past the chunk's edges,
      // where an offset in radii divides by zero.
      double[][] zero = {
         {8.5, 64, 8.5, 0, 1}, {8.5, 64, 8.3, 0, 1}, {8.0, 64, 8.0, 0, 1}, {8.3, 64, 8.5, 0, 2},
         {0.5, 64, 0.5, 0, 1}, {15.5, 64, 15.5, 0, 1}, {16.5, 64, 8.5, 0, 1}, {8.5, 64, 16.5, 0, 1},
         {-0.5, 64, 8.5, 0, 1}, {8.5, 64, -0.5, 0, 1}, {16.5, 64, 16.5, 0, 1}, {-0.5, 64, -0.5, 0, 1},
         {8.5, 64, 8.5, 2, 0}, {8.5, 64.5, 8.5, 2, 0}, {8.5, 64.25, 8.5, 2, 0}, {8.5, 64, 8.5, 0, 0},
         {8.5, 64.5, 8.5, 0, 0}, {8.5, -63.5, 8.5, 0, 1}, {8.5, 319, 8.5, 0, 1}, {24.5, 64, 8.5, 0, 1},
      };
      for (double[] c : zero) {
         ellipsoid(new ChunkPos(0, 0), c[0], c[1], c[2], c[3], c[4]);
      }
   }

   /**
    * Prints the cells one ellipsoid hands out to a unit ball test, then every cell it offers when nothing is
    * refused, each after the y the test was given.
    */
   static void ellipsoid(ChunkPos chunk, double x, double y, double z, double hr, double vr) {
      String shape = chunk.x() + " " + chunk.z() + " " + x + " " + y + " " + z + " " + hr + " " + vr + " :";
      StringBuilder sb = new StringBuilder("ellipsoid " + shape);
      CarverOutput output = new CarverOutput() {
         public void carve(int cx, int cy, int cz) { sb.append(' ').append(cx).append(',').append(cy).append(',').append(cz); }
         public int minY() { return -64; }
         public int maxY() { return 319; }
      };
      WorldCarver.carveEllipsoid(chunk, x, y, z, hr, vr, output, (dx, dy, dz, by) -> dx * dx + dy * dy + dz * dz >= 1.0);
      System.out.println(sb);
      StringBuilder offered = new StringBuilder("offered " + shape);
      CarverOutput all = new CarverOutput() {
         public void carve(int cx, int cy, int cz) { offered.append(' ').append(cx).append(',').append(cy).append(',').append(cz); }
         public int minY() { return -64; }
         public int maxY() { return 319; }
      };
      WorldCarver.carveEllipsoid(chunk, x, y, z, hr, vr, all, (dx, dy, dz, by) -> {
         offered.append(" y").append(by);
         return false;
      });
      System.out.println(offered);
   }

   /** The carvers' reach test, for walks spread out to well beyond where it gives up on a chunk. */
   static void reach() {
      RandomSource pick = new XoroshiroRandomSource(13);
      for (int i = 0; i < 20000; i++) {
         ChunkPos chunk = new ChunkPos(pick.nextInt(9) - 4, pick.nextInt(9) - 4);
         double x = chunk.getMinBlockX() + 8 + (pick.nextDouble() - 0.5) * 300;
         double z = chunk.getMinBlockZ() + 8 + (pick.nextDouble() - 0.5) * 300;
         int length = 1 + pick.nextInt(140);
         int step = pick.nextInt(length);
         float thickness = pick.nextFloat() * 12;
         boolean reach = WorldCarver.canReach(chunk, x, z, step, length, thickness);
         System.out.println("reach " + chunk.x() + " " + chunk.z() + " " + x + " " + z + " " + step + " " + length + " " + thickness + " : " + reach);
      }
      // Walks right on the edge, between the limits the margin gives when added up in single and in double
      // precision, to show which one it is.
      for (int i = 0; i < 4000; i++) {
         float thickness = pick.nextFloat() * 12;
         int length = 1 + pick.nextInt(140);
         double single = (double)(thickness + 18.0F);
         double wide = (double)thickness + 18.0;
         double low = Math.min(single * single, wide * wide);
         double high = Math.max(single * single, wide * wide);
         if (low == high) continue;
         double x = 8 + Math.sqrt((double)length * length + (low + high) / 2);
         boolean reach = WorldCarver.canReach(new ChunkPos(0, 0), x, 8.0, 0, length, thickness);
         System.out.println("reach 0 0 " + x + " 8.0 0 " + length + " " + thickness + " : " + reach);
      }
   }

   /**
    * Every chunk around the origin out to `radius` that starts the carver for world seed `seed`, seeded as a
    * large feature, and the cells it carves in each chunk it reaches.
    */
   static void carvers(final String name, final long seed, final int radius, final int limit) {
      WorldCarver carver = registries.lookupOrThrow(Registries.CARVER)
         .getOrThrow(ResourceKey.create(Registries.CARVER, Identifier.parse(name))).value();
      var context = VerticalAnchor.Context.from(generator, HEIGHT);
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
      var context = VerticalAnchor.Context.from(generator, HEIGHT);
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

   // ------------------------------------------------------------ features

   static String describe(final net.minecraft.world.level.block.state.BlockState state) {
      String name = net.minecraft.core.registries.BuiltInRegistries.BLOCK.getKey(state.getBlock()).toString();
      if (state.getProperties().isEmpty()) return name;
      StringBuilder sb = new StringBuilder(name).append('[');
      state.getValues().forEach(p -> sb.append(p.property().getName()).append('=').append(p.valueName()).append(','));
      sb.setCharAt(sb.length() - 1, ']');
      return sb.toString();
   }

   static net.minecraft.world.level.block.state.BlockState parseState(final String text) throws Exception {
      return net.minecraft.commands.arguments.blocks.BlockStateParser.parseForBlock(
         registries.lookupOrThrow(Registries.BLOCK), text, false).blockState();
   }

   /**
    * A synthetic world behind vanilla's level interface that logs every read and write. Its terrain is
    * given as layers from the bottom, `block*count,block*count,...`, with air above. Boxes of columns
    * may have layers of their own, each added as ` / x1..x2 z1..z2 : layers`; a later box wins.
    */
   static final class Fake implements java.lang.reflect.InvocationHandler {
      final Map<ChunkPos, net.minecraft.world.level.chunk.ProtoChunk> chunks = new HashMap<>();
      final Map<net.minecraft.core.BlockPos, net.minecraft.world.level.block.entity.BlockEntity> blockEntities = new HashMap<>();
      final List<net.minecraft.world.level.block.state.BlockState> layers;
      final List<Box> boxes = new ArrayList<>();
      final Holder<net.minecraft.world.level.biome.Biome> biome;
      /** When set, the biome outside this chunk. */
      Holder<net.minecraft.world.level.biome.Biome> outside;
      ChunkPos inside;
      final StringBuilder log;
      final int brightness = Integer.parseInt(System.getenv().getOrDefault("PROBE_BRIGHTNESS", "0"));
      boolean quiet;

      record Box(int x1, int x2, int z1, int z2, List<net.minecraft.world.level.block.state.BlockState> layers) {}

      Fake(final String terrain, final String biome, final StringBuilder log) throws Exception {
         String[] columns = terrain.split("/");
         layers = parseLayers(columns[0]);
         for (int i = 1; i < columns.length; i++) {
            String[] box = columns[i].split(":");
            String[] spans = box[0].trim().split(" ");
            String[] x = spans[0].split("\\.\\.");
            String[] z = spans[1].split("\\.\\.");
            boxes.add(new Box(Integer.parseInt(x[0]), Integer.parseInt(x[1]), Integer.parseInt(z[0]), Integer.parseInt(z[1]), parseLayers(box[1])));
         }
         this.biome = registries.lookupOrThrow(Registries.BIOME).getOrThrow(ResourceKey.create(Registries.BIOME, Identifier.parse(biome)));
         this.log = log;
      }

      static List<net.minecraft.world.level.block.state.BlockState> parseLayers(final String text) throws Exception {
         List<net.minecraft.world.level.block.state.BlockState> layers = new ArrayList<>();
         for (String layer : text.trim().split(",")) {
            String[] parts = layer.split("\\*");
            net.minecraft.world.level.block.state.BlockState state = parseState(parts[0]);
            int count = parts.length > 1 ? Integer.parseInt(parts[1]) : 1;
            for (int i = 0; i < count; i++) layers.add(state);
         }
         return layers;
      }

      /** The block the terrain has at a position before anything is placed. */
      net.minecraft.world.level.block.state.BlockState layer(final int x, final int y, final int z) {
         List<net.minecraft.world.level.block.state.BlockState> column = layers;
         for (Box box : boxes) {
            if (x >= box.x1 && x <= box.x2 && z >= box.z1 && z <= box.z2) column = box.layers;
         }
         int i = y + 64;
         return i >= 0 && i < column.size() ? column.get(i) : net.minecraft.world.level.block.Blocks.AIR.defaultBlockState();
      }

      /** The chunk at `x z`, made from the layers the first time it is asked for. */
      net.minecraft.world.level.chunk.ProtoChunk chunk(final int x, final int z) {
         return chunks.computeIfAbsent(new ChunkPos(x, z), pos -> {
            var chunk = new net.minecraft.world.level.chunk.ProtoChunk(pos, net.minecraft.world.level.chunk.UpgradeData.EMPTY, HEIGHT, factory(biome), null);
            chunk.fillNoiseBiomesFromNoise(factory, (qx, qy, qz) -> biomeAt(qx >> 2, qz >> 2));
            chunk.fillBiomes((bx, by, bz) -> biomeAt(bx >> 4, bz >> 4));
            for (int y = -64; y < 320; y++) {
               var section = chunk.getSection(chunk.getSectionIndex(y));
               for (int i = 0; i < 256; i++) {
                  var state = layer(pos.getMinBlockX() + (i & 15), y, pos.getMinBlockZ() + (i >> 4));
                  if (state != net.minecraft.world.level.block.Blocks.AIR.defaultBlockState()) section.setBlockState(i & 15, y & 15, i >> 4, state, false);
               }
            }
            return chunk;
         });
      }

      net.minecraft.world.level.block.state.BlockState get(final net.minecraft.core.BlockPos pos) {
         return chunk(pos.getX() >> 4, pos.getZ() >> 4).getBlockState(pos);
      }

      void set(final net.minecraft.core.BlockPos pos, final net.minecraft.world.level.block.state.BlockState state) {
         var old = get(pos);
         chunk(pos.getX() >> 4, pos.getZ() >> 4).setBlockState(pos, state, 0);
         if (!old.is(state.getBlock())) {
            blockEntities.remove(pos);
            if (state.hasBlockEntity() && state.getBlock() instanceof net.minecraft.world.level.block.EntityBlock block) {
               var entity = block.newBlockEntity(pos, state);
               if (entity != null) blockEntities.put(pos, entity);
            }
         } else if (blockEntities.containsKey(pos)) {
            blockEntities.get(pos).setBlockState(state);
         }
      }

      Holder<net.minecraft.world.level.biome.Biome> biomeAt(final int chunkX, final int chunkZ) {
         return outside != null && (chunkX != inside.x() || chunkZ != inside.z()) ? outside : biome;
      }

      int height(final net.minecraft.world.level.levelgen.Heightmap.Types type, final int x, final int z) {
         for (int y = 319; y >= -64; y--) {
            if (type.isOpaque().test(get(new net.minecraft.core.BlockPos(x, y, z)))) return y + 1;
         }
         return -64;
      }

      void line(final String text) {
         if (!quiet) log.append(text).append('\n');
      }

      public Object invoke(final Object proxy, final java.lang.reflect.Method method, final Object[] args) throws Throwable {
         switch (method.getName()) {
            case "getBlockState": {
               net.minecraft.core.BlockPos pos = (net.minecraft.core.BlockPos)args[0];
               net.minecraft.world.level.block.state.BlockState state = get(pos);
               line("get " + pos.getX() + " " + pos.getY() + " " + pos.getZ() + " " + describe(state));
               return state;
            }
            case "getFluidState": {
               net.minecraft.core.BlockPos pos = (net.minecraft.core.BlockPos)args[0];
               net.minecraft.world.level.block.state.BlockState state = get(pos);
               line("fluid " + pos.getX() + " " + pos.getY() + " " + pos.getZ() + " " + describe(state));
               return state.getFluidState();
            }
            case "isStateAtPosition": {
               net.minecraft.core.BlockPos pos = (net.minecraft.core.BlockPos)args[0];
               net.minecraft.world.level.block.state.BlockState state = get(pos);
               @SuppressWarnings("unchecked")
               boolean result = ((java.util.function.Predicate<net.minecraft.world.level.block.state.BlockState>)args[1]).test(state);
               line("test " + pos.getX() + " " + pos.getY() + " " + pos.getZ() + " " + describe(state) + " " + result);
               return result;
            }
            case "isFluidAtPosition": {
               net.minecraft.core.BlockPos pos = (net.minecraft.core.BlockPos)args[0];
               net.minecraft.world.level.block.state.BlockState state = get(pos);
               @SuppressWarnings("unchecked")
               boolean result = ((java.util.function.Predicate<net.minecraft.world.level.material.FluidState>)args[1]).test(state.getFluidState());
               line("testfluid " + pos.getX() + " " + pos.getY() + " " + pos.getZ() + " " + describe(state) + " " + result);
               return result;
            }
            case "setBlock": {
               net.minecraft.core.BlockPos pos = ((net.minecraft.core.BlockPos)args[0]).immutable();
               net.minecraft.world.level.block.state.BlockState state = (net.minecraft.world.level.block.state.BlockState)args[1];
               line("set " + pos.getX() + " " + pos.getY() + " " + pos.getZ() + " " + describe(state) + " " + args[2]);
               set(pos, state);
               return true;
            }
            case "destroyBlock":
            case "removeBlock": {
               net.minecraft.core.BlockPos pos = ((net.minecraft.core.BlockPos)args[0]).immutable();
               line("remove " + pos.getX() + " " + pos.getY() + " " + pos.getZ());
               set(pos, net.minecraft.world.level.block.Blocks.AIR.defaultBlockState());
               return true;
            }
            case "getHeight": {
               if (args == null || args.length == 0) return 384;
               net.minecraft.world.level.levelgen.Heightmap.Types type = (net.minecraft.world.level.levelgen.Heightmap.Types)args[0];
               if (args[1] instanceof net.minecraft.core.BlockPos pos) {
                  int h = height(type, pos.getX(), pos.getZ());
                  line("height " + type + " " + pos.getX() + " " + pos.getZ() + " " + h);
                  return h;
               }
               int h = height(type, (Integer)args[1], (Integer)args[2]);
               line("height " + type + " " + args[1] + " " + args[2] + " " + h);
               return h;
            }
            case "getHeightmapPos": {
               net.minecraft.world.level.levelgen.Heightmap.Types type = (net.minecraft.world.level.levelgen.Heightmap.Types)args[0];
               net.minecraft.core.BlockPos pos = (net.minecraft.core.BlockPos)args[1];
               int h = height(type, pos.getX(), pos.getZ());
               line("height " + type + " " + pos.getX() + " " + pos.getZ() + " " + h);
               return new net.minecraft.core.BlockPos(pos.getX(), h, pos.getZ());
            }
            case "getMinY": return -64;
            case "getSeaLevel": return 63;
            case "getBrightness":
            case "getRawBrightness": return brightness;
            case "getSeed": return 42L;
            case "getUncachedBiome":
            case "getBiome": {
               var pos = args[0] instanceof net.minecraft.core.BlockPos p ? p
                  : new net.minecraft.core.BlockPos((Integer)args[0], (Integer)args[1], (Integer)args[2]);
               line("biome " + pos.getX() + " " + pos.getY() + " " + pos.getZ());
               return biomeAt(pos.getX() >> 4, pos.getZ() >> 4);
            }
            case "getNoiseBiome":
            case "getUncachedNoiseBiome":
               line("noisebiome " + args[0] + " " + args[1] + " " + args[2]);
               return biomeAt((Integer)args[0] >> 2, (Integer)args[2] >> 2);
            case "addFreshEntity": {
               var entity = (net.minecraft.world.entity.Entity)args[0];
               line("entity " + entity.getX() + " " + entity.getY() + " " + entity.getZ());
               return true;
            }
            case "getLevel": return serverLevel();
            case "getChunk":
               if (args[0] instanceof net.minecraft.core.BlockPos pos) return chunk(pos.getX() >> 4, pos.getZ() >> 4);
               return chunk((Integer)args[0], (Integer)args[1]);
            case "hasChunk": return true;
            case "getLevelData": line("leveldata"); return null;
            case "registryAccess": return access;
            case "ensureCanWrite": return true;
            case "setCurrentlyGenerating":
               @SuppressWarnings("unchecked")
               String what = args[0] == null ? "nothing" : ((Supplier<String>)args[0]).get();
               line("generating " + what);
               return null;
            case "isClientSide": return false;
            case "environmentAttributes": return net.minecraft.world.attribute.EnvironmentAttributeReader.EMPTY; // Lava's tick rate.
            case "getBlockEntity": {
               line("blockentity " + args[0]);
               var entity = blockEntities.get(args[0]);
               if (method.getReturnType() == java.util.Optional.class) {
                  return entity != null && entity.getType() == args[1] ? java.util.Optional.of(entity) : java.util.Optional.empty();
               }
               return entity;
            }
            case "scheduleTick": line("tick " + args[0]); return null;
            case "playSound":
            case "levelEvent": return null;
            case "getRandom": line("levelrandom"); return RandomSource.create(0);
            case "toString": return "Fake";
            case "hashCode": return 0;
            case "equals": return proxy == args[0];
            default:
               if (method.isDefault()) return java.lang.reflect.InvocationHandler.invokeDefault(proxy, method, args);
               throw new UnsupportedOperationException(method.toString());
         }
      }
   }

   // Creating a crystal needs an entity id even on a level without tracking.
   static class ProbeLevel extends net.minecraft.server.level.ServerLevel {
      private ProbeLevel() {
         super(null, null, null, null, null, null, null, false);
      }

      private int counter;
      @Override public int getNextEntityId() { return ++counter; }
   }

   static net.minecraft.server.level.ServerLevel serverLevel;

   // The pale oak ground decorator gets its configured feature and generator
   // from a concrete server level. Give it just those two references. Every
   // block read and write still goes through the fake world.
   static net.minecraft.server.level.ServerLevel serverLevel() throws Exception {
      if (serverLevel == null) {
         Field allocator = sun.misc.Unsafe.class.getDeclaredField("theUnsafe");
         allocator.setAccessible(true);
         var unsafe = (sun.misc.Unsafe) allocator.get(null);
         serverLevel = (net.minecraft.server.level.ServerLevel) levelStub(ProbeLevel.class, unsafe);
      }
      return serverLevel;
   }

   static Object server;

   // A bare server behind the fake level's server level, for what vanilla
   // fetches through it. Nothing in it runs.
   static Object server() throws Exception {
      if (server == null) {
         var allocator = sun.misc.Unsafe.class.getDeclaredField("theUnsafe");
         allocator.setAccessible(true);
         var unsafe = (sun.misc.Unsafe) allocator.get(null);
         server = unsafe.allocateInstance(net.minecraft.server.dedicated.DedicatedServer.class);
         bindField(net.minecraft.server.level.ServerLevel.class, serverLevel(), server);
      }
      return server;
   }

   // A seeded fill only needs the server's loot registry holder.
   static void prepareLootServer() throws Exception {
      var allocator = sun.misc.Unsafe.class.getDeclaredField("theUnsafe");
      allocator.setAccessible(true);
      var unsafe = (sun.misc.Unsafe) allocator.get(null);
      var resources = unsafe.allocateInstance(net.minecraft.server.ReloadableServerResources.class);
      var holder = new net.minecraft.server.ReloadableServerRegistries.Holder(registries);
      bindField(net.minecraft.server.ReloadableServerResources.class, resources, holder);
      var type = Class.forName("net.minecraft.server.MinecraftServer$ReloadableResources");
      var constructor = type.getDeclaredConstructors()[0];
      constructor.setAccessible(true);
      bindField(net.minecraft.server.MinecraftServer.class, server(), constructor.newInstance(null, resources));
      prepareFlags();
   }

   static void prepareFlags() throws Exception {
      var dataType = net.minecraft.world.level.storage.WorldData.class;
      var worldData = java.lang.reflect.Proxy.newProxyInstance(dataType.getClassLoader(), new Class<?>[]{dataType}, (proxy, method, args) -> {
         if (method.getName().equals("enabledFeatures")) return net.minecraft.world.flag.FeatureFlags.DEFAULT_FLAGS;
         throw new UnsupportedOperationException(method.toString());
      });
      bindField(net.minecraft.server.MinecraftServer.class, server(), worldData);
   }

   // Fossils fetch their structure templates from the server. The manager
   // reads them from the vanilla data pack, as a real server's does. It also
   // wants a world folder to look for saved templates in: an empty one in the
   // working directory.
   static void prepareTemplateServer() throws Exception {
      var storage = net.minecraft.world.level.storage.LevelStorageSource.createDefault(java.nio.file.Path.of("probe-saves")).createAccess("empty");
      var manager = new net.minecraft.world.level.levelgen.structure.templatesystem.StructureTemplateManager(
         resources, storage, net.minecraft.util.datafix.DataFixers.getDataFixer(), registries.lookupOrThrow(Registries.BLOCK));
      bindField(net.minecraft.server.MinecraftServer.class, server(), manager);
      prepareFlags();
   }

   static void bindField(final Class<?> owner, final Object target, final Object value) throws Exception {
      var field = java.util.Arrays.stream(owner.getDeclaredFields())
         .filter(f -> f.getType().isInstance(value)).findFirst().orElseThrow();
      field.setAccessible(true);
      field.set(target, value);
   }

   static Object levelStub(Class<?> type, sun.misc.Unsafe unsafe) throws Exception {
      if (type == net.minecraft.world.level.chunk.status.WorldGenContext.class) {
         var constructor = type.getDeclaredConstructors()[0];
         Object[] args = java.util.Arrays.stream(constructor.getParameterTypes())
            .map(t -> t.isInstance(generator) ? generator : null).toArray();
         return constructor.newInstance(args);
      }
      Object object = unsafe.allocateInstance(type);
      for (Class<?> c = type; c != null; c = c.getSuperclass()) {
         for (Field field : c.getDeclaredFields()) {
            if (java.lang.reflect.Modifier.isStatic(field.getModifiers())) continue;
            Class<?> fieldType = field.getType();
            Object value = null;
            if (fieldType == net.minecraft.core.RegistryAccess.class) value = access;
            else if (fieldType == net.minecraft.server.level.ServerChunkCache.class
               || fieldType == net.minecraft.server.level.ChunkMap.class
               || fieldType == net.minecraft.world.level.chunk.status.WorldGenContext.class) {
               value = levelStub(fieldType, unsafe);
            }
            if (value != null) {
               field.setAccessible(true);
               field.set(object, value);
            }
         }
      }
      return object;
   }

   static net.minecraft.core.RegistryAccess access;
   static net.minecraft.world.level.chunk.PalettedContainerFactory factory;

   static net.minecraft.world.level.chunk.PalettedContainerFactory factory(final Holder<net.minecraft.world.level.biome.Biome> fallback) {
      if (factory == null) {
         net.minecraft.core.IdMapper<Holder<net.minecraft.world.level.biome.Biome>> biomes = new net.minecraft.core.IdMapper<>();
         registries.lookupOrThrow(Registries.BIOME).listElements().forEach(biomes::add);
         factory = new net.minecraft.world.level.chunk.PalettedContainerFactory(
            net.minecraft.world.level.chunk.Strategy.createForBlockStates(net.minecraft.world.level.block.Block.BLOCK_STATE_REGISTRY),
            net.minecraft.world.level.block.Blocks.AIR.defaultBlockState(), null,
            fallback, net.minecraft.world.level.chunk.Strategy.createForNoiseBiomes(biomes), null,
            net.minecraft.world.level.chunk.Strategy.createForBiomes(biomes), null);
      }
      return factory;
   }

   /** Copies of the worldgen registries the decoration looks things up in, holding the same values. */
   @SuppressWarnings({"unchecked", "rawtypes"})
   static net.minecraft.core.RegistryAccess access() {
      List<net.minecraft.core.Registry<?>> list = new ArrayList<>();
      for (ResourceKey key : List.of(Registries.PLACED_FEATURE, Registries.STRUCTURE, Registries.BIOME, Registries.FEATURE)) {
         var registry = new net.minecraft.core.MappedRegistry(key, com.mojang.serialization.Lifecycle.stable());
         registries.lookupOrThrow(key).listElements().forEach(h -> {
            var holder = (Holder.Reference)h;
            registry.register(holder.key(), holder.value(), net.minecraft.core.RegistrationInfo.BUILT_IN);
         });
         list.add(registry.freeze());
      }
      return new net.minecraft.core.RegistryAccess.ImmutableRegistryAccess(list);
   }

   static net.minecraft.world.level.WorldGenLevel fakeLevel(final Fake fake) {
      if (access == null) access = access();
      return (net.minecraft.world.level.WorldGenLevel)java.lang.reflect.Proxy.newProxyInstance(
         FeatureProbe.class.getClassLoader(), new Class<?>[]{net.minecraft.world.level.WorldGenLevel.class}, fake);
   }

   /**
    * Places one placed feature (a registry id, or inline JSON) at `x y z` on the given terrain, with a feature
    * random seeded with `seed`, tracing every draw, read and write in order.
    */
   static void place(final String feature, final String terrain, final long seed, final int x, final int y, final int z, final String biome) throws Exception {
      com.mojang.serialization.DynamicOps<com.google.gson.JsonElement> ops = registries.createSerializationContext(com.mojang.serialization.JsonOps.INSTANCE);
      PlacedFeature placed = feature.startsWith("{")
         ? PlacedFeature.DIRECT_CODEC.parse(ops, com.google.gson.JsonParser.parseString(feature)).getOrThrow()
         : registries.lookupOrThrow(Registries.PLACED_FEATURE).getOrThrow(ResourceKey.create(Registries.PLACED_FEATURE, Identifier.parse(feature))).value();
      StringBuilder log = new StringBuilder();
      Fake fake = new Fake(terrain, biome, log);
      if (server == null) prepareTemplateServer();
      Recording random = new Recording(new WorldgenRandom(new XoroshiroRandomSource(seed)), log);
      net.minecraft.world.level.WorldGenLevel level = fakeLevel(fake);
      net.minecraft.core.BlockPos origin = new net.minecraft.core.BlockPos(x, y, z);
      boolean placedAny;
      String mode = System.getenv().getOrDefault("PROBE_MODE", "auto");
      boolean biomeCheck = placed.placement().stream().anyMatch(m -> m instanceof net.minecraft.world.level.levelgen.placement.BiomeFilter);
      if (mode.equals("auto") && biomeCheck) {
         var placer = new net.minecraft.world.level.levelgen.placement.FeaturePlacer(level, generator);
         placedAny = placer.placeWithBiomeCheck(placed, random, origin);
      } else if (mode.equals("place") || mode.equals("auto")) {
         placedAny = placed.place(level, generator, random, origin);
      } else {
         // The placed feature's own modifiers, applied in turn with it as the top feature, so the biome filter
         // has something to check.
         var context = new net.minecraft.world.level.levelgen.placement.PlacementContext(level, generator, java.util.Optional.of(placed));
         List<net.minecraft.core.BlockPos> positions = List.of(origin);
         if (!mode.equals("breadth")) {
            boolean[] any = {false};
            depth(context, random, placed, 0, origin, level, any, log);
            placedAny = any[0];
         } else {
            for (var modifier : placed.placement()) {
               List<net.minecraft.core.BlockPos> next = new ArrayList<>();
               for (var pos : positions) modifier.modify(context, random, pos, p -> next.add(p.immutable()));
               positions = next;
            }
            placedAny = false;
            for (var pos : positions) {
               log.append("feature ").append(pos.getX()).append(' ').append(pos.getY()).append(' ').append(pos.getZ()).append('\n');
               placedAny |= placed.feature().value().place(level, generator, random, pos);
            }
         }
      }
      log.append("result ").append(placedAny).append('\n');
      finals(fake, log);
      if (System.getenv().containsKey("PROBE_NEXT_RANDOM")) {
         log.append("next random ").append(random.inner.nextLong()).append('\n');
      }
      System.out.print(log);
   }

   static void depth(final net.minecraft.world.level.levelgen.placement.PlacementContext context, final RandomSource random, final PlacedFeature placed, final int index,
         final net.minecraft.core.BlockPos pos, final net.minecraft.world.level.WorldGenLevel level, final boolean[] any, final StringBuilder log) {
      if (index == placed.placement().size()) {
         log.append("feature ").append(pos.getX()).append(' ').append(pos.getY()).append(' ').append(pos.getZ()).append('\n');
         any[0] |= placed.feature().value().place(level, generator, random, pos);
         return;
      }
      placed.placement().get(index).modify(context, random, pos, p -> depth(context, random, placed, index + 1, p.immutable(), level, any, log));
   }

   /**
    * Runs vanilla's whole decoration of chunk `cx cz` on the fake level, with `biome` in the chunk and `outside`
    * around it, logging which feature runs and what it touches.
    */
   static void decorate(final String terrain, final String biome, final String outside, final int cx, final int cz) throws Exception {
      StringBuilder log = new StringBuilder();
      Fake fake = new Fake(terrain, biome, log);
      fake.inside = new ChunkPos(cx, cz);
      fake.outside = registries.lookupOrThrow(Registries.BIOME).getOrThrow(ResourceKey.create(Registries.BIOME, Identifier.parse(outside)));
      var chunk = fake.chunk(cx, cz);
      net.minecraft.world.level.WorldGenLevel level = fakeLevel(fake);
      var structures = new net.minecraft.world.level.StructureManager(level, new net.minecraft.world.level.levelgen.WorldOptions(42, false, false), null) {
         @Override public boolean shouldGenerateStructures() { return false; }
         @Override public List<net.minecraft.world.level.levelgen.structure.StructureStart> startsForStructure(int x, int z, java.util.function.Predicate<net.minecraft.world.level.levelgen.structure.Structure> p) { return List.of(); }
      };
      for (int dx = -1; dx <= 1; dx++) for (int dz = -1; dz <= 1; dz++) fake.chunk(cx + dx, cz + dz);
      try {
         generator.applyBiomeDecoration(level, chunk, structures);
      } catch (RuntimeException e) {
         System.out.print(log);
         Throwable cause = e;
         while (cause.getCause() != null) cause = cause.getCause();
         System.out.println("failed: " + cause);
         for (var frame : cause.getStackTrace()) if (frame.getClassName().startsWith("FeatureProbe")) System.out.println("  at " + frame);
         return;
      }
      finals(fake, log);
      System.out.print(log);
   }

   /**
    * A simplex noise built from a recording random: the draws it makes, then values at scattered points, as
    * float bits. Then the biome info noise at points, to find how it is built.
    */
   static void simplex() {
      for (long seed : new long[]{0, 2345, -7}) {
         StringBuilder log = new StringBuilder();
         var noise = new net.minecraft.world.level.levelgen.synth.SimplexNoise(new Recording(new WorldgenRandom(new LegacyRandomSource(seed)), log));
         System.out.println("simplex legacy " + seed + " draws " + log.toString().replace('\n', ';'));
         RandomSource pick = new XoroshiroRandomSource(seed);
         for (int i = 0; i < 400; i++) {
            double x = (pick.nextDouble() - 0.5) * (i < 200 ? 20 : 4000);
            double z = (pick.nextDouble() - 0.5) * (i < 200 ? 20 : 4000);
            System.out.println("value " + seed + " " + Double.doubleToRawLongBits(x) + " " + Double.doubleToRawLongBits(z) + " : " + Float.floatToRawIntBits(noise.get(x, z)));
         }
      }
      RandomSource pick = new XoroshiroRandomSource(99);
      for (int i = 0; i < 400; i++) {
         double x = Math.floor((pick.nextDouble() - 0.5) * 20000);
         double z = Math.floor((pick.nextDouble() - 0.5) * 20000);
         System.out.println("info " + Double.doubleToRawLongBits(x) + " " + Double.doubleToRawLongBits(z) + " : " + Float.floatToRawIntBits(net.minecraft.world.level.biome.Biome.BIOME_INFO_NOISE.get(x, z)) + " " + Float.floatToRawIntBits(net.minecraft.world.level.biome.Biome.FROZEN_TEMPERATURE_NOISE.get(x, z)));
      }
   }

   /** Every block that differs from the layers, including writes made straight into chunk sections. */
   static void finals(final Fake fake, final StringBuilder log) {
      fake.blockEntities.entrySet().stream().sorted(Map.Entry.comparingByKey()).forEach(entry -> {
         var at = entry.getKey();
         var nbt = entry.getValue().saveWithFullMetadata(registries);
         var bytes = new java.io.ByteArrayOutputStream();
         try (var output = new java.io.DataOutputStream(bytes)) {
            net.minecraft.nbt.NbtIo.write(nbt, output);
         } catch (java.io.IOException error) {
            throw new java.io.UncheckedIOException(error);
         }
         log.append("block entity ").append(at.getX()).append(' ').append(at.getY()).append(' ').append(at.getZ())
            .append(' ').append(java.util.HexFormat.of().formatHex(bytes.toByteArray())).append('\n');
         log.append("nbt ").append(nbt).append('\n');
         var update = entry.getValue().getUpdateTag(registries);
         if (!update.isEmpty()) log.append("update nbt ").append(update).append('\n');
      });
      fake.chunks.entrySet().stream().sorted(Comparator.comparing((Map.Entry<ChunkPos, net.minecraft.world.level.chunk.ProtoChunk> e) -> e.getKey().x()).thenComparing(e -> e.getKey().z())).forEach(entry -> {
         var pos = entry.getKey();
         var c = entry.getValue();
         var updates = c.getPostProcessing();
         for (int i = 0; i < updates.length; i++) {
            if (updates[i] == null) continue;
            for (short offset : updates[i]) {
               var at = net.minecraft.world.level.chunk.ProtoChunk.unpackOffsetCoordinates(offset, c.getSectionYFromSectionIndex(i), pos);
               log.append("postprocess ").append(at.getX()).append(' ').append(at.getY()).append(' ').append(at.getZ()).append('\n');
            }
         }
         for (int y = -64; y < 320; y++) for (int i = 0; i < 256; i++) {
            var at = new net.minecraft.core.BlockPos(pos.getMinBlockX() + (i & 15), y, pos.getMinBlockZ() + (i >> 4));
            var state = c.getBlockState(at);
            if (state != fake.layer(at.getX(), y, at.getZ())) log.append("final ").append(at.getX()).append(' ').append(y).append(' ').append(at.getZ()).append(' ').append(describe(state)).append('\n');
         }
      });
   }
}
