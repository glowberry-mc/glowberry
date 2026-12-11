import com.google.gson.JsonElement;
import com.google.gson.JsonParser;
import com.mojang.serialization.JsonOps;
import java.io.BufferedReader;
import java.io.InputStreamReader;
import java.io.PrintStream;
import java.util.HashMap;
import java.util.List;
import java.util.Map;
import net.minecraft.SharedConstants;
import net.minecraft.core.Holder;
import net.minecraft.core.HolderLookup;
import net.minecraft.core.registries.Registries;
import net.minecraft.data.registries.VanillaRegistries;
import net.minecraft.resources.Identifier;
import net.minecraft.resources.RegistryOps;
import net.minecraft.resources.ResourceKey;
import net.minecraft.server.Bootstrap;
import net.minecraft.util.RandomSource;
import net.minecraft.world.level.biome.Biome;
import net.minecraft.world.level.biome.Climate;
import net.minecraft.world.level.biome.MultiNoiseBiomeSource;
import net.minecraft.world.level.biome.MultiNoiseBiomeSourceParameterLists;
import net.minecraft.world.level.levelgen.LegacyRandomSource;
import net.minecraft.world.level.levelgen.NoiseGeneratorSettings;
import net.minecraft.world.level.levelgen.RandomState;
import net.minecraft.world.level.levelgen.XoroshiroRandomSource;
import net.minecraft.world.level.levelgen.densityfunction.DensityBuffer;
import net.minecraft.world.level.levelgen.densityfunction.DensityFunction;
import net.minecraft.world.level.levelgen.densityfunction.DensitySampler;
import net.minecraft.world.level.levelgen.densityfunction.DensityVolume;
import net.minecraft.world.level.levelgen.densityfunction.SamplerContext;
import net.minecraft.world.level.levelgen.densityfunction.ScopedDensityBuffer;
import net.minecraft.world.level.levelgen.synth.Noise;
import net.minecraft.world.level.levelgen.synth.NormalNoise;

/**
 * Answers one question about vanilla's worldgen per input line, treating Mojang's classes as a
 * black box. Used to check Glowberry's terrain generator. Numbers print as decimal
 * and as raw float (or double) bits in hex.
 *
 * <pre>
 * state SEED                      pick the seed for the following lines
 * noise ID X Y Z                  a registered noise at a point (doubles)
 * noise2 ID X Z                   its two dimensional form
 * nn JSON LO HI X Y Z             sample blended octave noise from JSON and two random state words
 * nn2 JSON LO HI X Z
 * nnlegacy JSON SEED X Y Z        the same from a legacy random
 * nnnether JSON SEED X Y Z        the same made the way the Nether's climate noises are
 * nnvol JSON LO HI XZS YS AMP MINX MINY MINZ SX SY SZ STX STY STZ   add a grid of noise onto zeros
 * df JSON X Y Z                   a density function at a block, uncached
 * dfc JSON X Y Z                  the same through a caching context
 * dfv JSON MINX MINY MINZ SX SY SZ STX STY STZ   a volume through a fresh caching context
 * climate X Y Z                   the climate sampler (uncached) at X Y Z
 * biome T H C E D W               the overworld parameter list's answer for quantised values
 * biomefresh T H C E D W          the same on a fresh thread
 * rtree                           the parameter list's search tree, depth first: "sub N" per
 *                                 node with its child count, "leaf I" per entry by list index
 * trace T H C E D W               which tree nodes a fresh-thread search measures, in order
 * fluid X Y Z                     the fluid status vanilla's generator gives a block outside aquifers
 * aq CX CZ X Y Z DENSITY          the aquifer of chunk CX CZ's answer for a block given its density:
 *                                 the block, or "solid", and "update" if it schedules a fluid tick
 * aqcall CX CZ NAME ARGS...       calls one of that aquifer's own methods by name with int, double
 *                                 or fluid status ("LEVEL:BLOCK") arguments, as a black box
 * aqfield CX CZ NAME              one of its fields, arrays printed in full
 * aqrand CX CZ X Y Z              the first long of its positional random at a block
 * ms NAME ARGS...                 calls one of the material system's own methods with int arguments
 * rf NAME X Y Z                   the first 64-bit draw from a named random stream at a block
 * column NAME X Z TOP LAYERS ARGS...  runs one of the material system's column extensions ("eroded"
 *                                 or "frozen") with TOP as its height argument on a column described
 *                                 by LAYERS, "BLOCK@Y" from the bottom up separated by commas (each
 *                                 block fills up to the next), printing the blocks it sets as
 *                                 "Y:BLOCK"; frozen takes MINSURFACE BIOME as ARGS
 * cold BIOME X Y Z                whether a biome is cold enough to snow at a block, and whether a
 *                                 frozen ocean iceberg melts slightly there
 * bnoise FIELD X Z                one of the biome class's own static two dimensional noises
 *                                 (named by field) at X Z
 * zoom SEED X Y Z                 which quart cell's biome the biome manager gives a block, for a world
 *                                 seed, as "QX QY QZ"
 * </pre>
 */
public final class Probe {
   static HolderLookup.Provider registries;
   static RegistryOps<JsonElement> ops;
   static RandomState state;
   static NoiseGeneratorSettings settings;
   static HolderLookup.RegistryLookup<NormalNoise> noises;
   static Climate.ParameterList<Holder<Biome>> parameters;
   static final Map<String, DensityFunction> parsed = new HashMap<>();
   static net.minecraft.world.level.levelgen.NoiseBasedChunkGenerator generator;
   static final Map<Long, net.minecraft.world.level.levelgen.NoiseChunk> noiseChunks = new HashMap<>();

   public static void main(final String[] args) throws Exception {
      SharedConstants.tryDetectVersion();
      Bootstrap.bootStrap();
      registries = VanillaRegistries.createWorldLookup();
      ops = RegistryOps.create(JsonOps.INSTANCE, registries);
      noises = registries.lookupOrThrow(Registries.NOISE);
      settings = registries.lookupOrThrow(Registries.NOISE_SETTINGS).getOrThrow(NoiseGeneratorSettings.OVERWORLD).value();
      MultiNoiseBiomeSource source = MultiNoiseBiomeSource.createFromPreset(
         registries.lookupOrThrow(Registries.MULTI_NOISE_BIOME_SOURCE_PARAMETER_LIST).getOrThrow(MultiNoiseBiomeSourceParameterLists.OVERWORLD)
      );
      java.lang.reflect.Method m = MultiNoiseBiomeSource.class.getDeclaredMethod("parameters");
      m.setAccessible(true);
      @SuppressWarnings("unchecked")
      Climate.ParameterList<Holder<Biome>> list = (Climate.ParameterList<Holder<Biome>>)m.invoke(source);
      parameters = list;
      generator = new net.minecraft.world.level.levelgen.NoiseBasedChunkGenerator(
         source, registries.lookupOrThrow(Registries.NOISE_SETTINGS).getOrThrow(NoiseGeneratorSettings.OVERWORLD)
      );
      state = RandomState.createForTesting(noises, 0L, settings);

      PrintStream out = new PrintStream(new java.io.FileOutputStream(java.io.FileDescriptor.out), false);
      BufferedReader in = new BufferedReader(new InputStreamReader(System.in));
      String line;
      while ((line = in.readLine()) != null) {
         if (line.isBlank()) continue;
         try {
            out.println(answer(line.trim().split(" ")));
         } catch (Throwable t) {
            out.println("error " + t);
         }
      }
      out.flush();
   }

   static String answer(final String[] a) throws Exception {
      switch (a[0]) {
         case "state" -> {
            state = RandomState.createForTesting(noises, Long.parseLong(a[1]), settings);
            noiseChunks.clear();
            return "ok";
         }
         case "fluid" -> {
            net.minecraft.world.level.levelgen.Aquifer.FluidStatus status =
               fluidPicker().computeFluid(Integer.parseInt(a[1]), Integer.parseInt(a[2]), Integer.parseInt(a[3]));
            return status.fluidLevel() + " " + net.minecraft.core.registries.BuiltInRegistries.BLOCK.getKey(status.fluidType().getBlock());
         }
         case "aq" -> {
            int cx = Integer.parseInt(a[1]), cz = Integer.parseInt(a[2]);
            net.minecraft.world.level.levelgen.NoiseChunk chunk = noiseChunks.computeIfAbsent(
               net.minecraft.world.level.ChunkPos.pack(cx, cz),
               k -> {
                  try {
                     return new net.minecraft.world.level.levelgen.NoiseChunk(
                        state, new DensityVolume(16, 384, 16, cx * 16, -64, cz * 16), net.minecraft.util.context.ContextMap.EMPTY,
                        settings.noiseRouter().finalDensity(), settings.aquifers().orElse(null), fluidPicker()
                     );
                  } catch (Exception e) {
                     throw new RuntimeException(e);
                  }
               }
            );
            net.minecraft.world.level.levelgen.Aquifer aquifer = chunk.aquifer();
            if (a.length == 4) return "ok";
            net.minecraft.world.level.block.state.BlockState block =
               aquifer.computeSubstance(Integer.parseInt(a[3]), Integer.parseInt(a[4]), Integer.parseInt(a[5]), Double.parseDouble(a[6]));
            String name = block == null ? "solid" : net.minecraft.core.registries.BuiltInRegistries.BLOCK.getKey(block.getBlock()).getPath();
            return name + (aquifer.shouldScheduleFluidUpdate() ? " update" : "");
         }
         case "aqcall", "aqfield", "aqrand" -> {
            answer(new String[] {"aq", a[1], a[2], "x"});
            Object aquifer = noiseChunks.get(net.minecraft.world.level.ChunkPos.pack(Integer.parseInt(a[1]), Integer.parseInt(a[2]))).aquifer();
            Class<?> type = aquifer.getClass();
            if (a[0].equals("aqfield")) {
               java.lang.reflect.Field field = type.getDeclaredField(a[3]);
               field.setAccessible(true);
               return show(field.get(aquifer));
            }
            if (a[0].equals("aqrand")) {
               java.lang.reflect.Field field = type.getDeclaredField("positionalRandomFactory");
               field.setAccessible(true);
               return Long.toString(((net.minecraft.world.level.levelgen.PositionalRandomFactory)field.get(aquifer))
                  .at(Integer.parseInt(a[3]), Integer.parseInt(a[4]), Integer.parseInt(a[5])).nextLong());
            }
            for (java.lang.reflect.Method m : type.getDeclaredMethods()) {
               if (!m.getName().equals(a[3]) || m.getParameterCount() != a.length - 4) continue;
               Class<?>[] params = m.getParameterTypes();
               Object[] args = new Object[params.length];
               for (int i = 0; i < params.length; i++) {
                  String v = a[4 + i];
                  if (params[i] == int.class) args[i] = Integer.parseInt(v);
                  else if (params[i] == double.class) args[i] = Double.parseDouble(v);
                  else if (params[i] == org.apache.commons.lang3.mutable.MutableDouble.class) args[i] = new org.apache.commons.lang3.mutable.MutableDouble(v.equals("nan") ? Double.NaN : Double.parseDouble(v));
                  else if (params[i] == net.minecraft.world.level.levelgen.Aquifer.FluidStatus.class) {
                     String[] parts = v.split(":", 2);
                     args[i] = new net.minecraft.world.level.levelgen.Aquifer.FluidStatus(
                        Integer.parseInt(parts[0]),
                        net.minecraft.core.registries.BuiltInRegistries.BLOCK.getValue(Identifier.parse(parts[1])).defaultBlockState()
                     );
                  } else throw new IllegalArgumentException("argument type " + params[i]);
               }
               m.setAccessible(true);
               Object[] holders = args;
               Object result = m.invoke(java.lang.reflect.Modifier.isStatic(m.getModifiers()) ? null : aquifer, args);
               StringBuilder sb = new StringBuilder(show(result));
               for (Object h : holders) if (h instanceof org.apache.commons.lang3.mutable.MutableDouble d) sb.append(" holder ").append(dd(d.doubleValue()));
               return sb.toString();
            }
            throw new IllegalArgumentException("no method " + a[3]);
         }
         case "ms" -> {
            Object system = state.materialSystem();
            for (java.lang.reflect.Method m : system.getClass().getDeclaredMethods()) {
               if (!m.getName().equals(a[1]) || m.getParameterCount() != a.length - 2) continue;
               Object[] args = new Object[a.length - 2];
               for (int i = 0; i < args.length; i++) args[i] = Integer.parseInt(a[2 + i]);
               m.setAccessible(true);
               Object result = m.invoke(java.lang.reflect.Modifier.isStatic(m.getModifiers()) ? null : system, args);
               if (result instanceof net.minecraft.world.level.block.state.BlockState b)
                  return net.minecraft.core.registries.BuiltInRegistries.BLOCK.getKey(b.getBlock()).getPath();
               return show(result);
            }
            throw new IllegalArgumentException("no method " + a[1]);
         }
         case "rf" -> {
            return Long.toString(state.getOrCreateRandomFactory(Identifier.parse(a[1]))
               .at(Integer.parseInt(a[2]), Integer.parseInt(a[3]), Integer.parseInt(a[4])).nextLong());
         }
         case "column" -> {
            int x = Integer.parseInt(a[2]), z = Integer.parseInt(a[3]), top = Integer.parseInt(a[4]);
            Map<Integer, net.minecraft.world.level.block.state.BlockState> set = new java.util.TreeMap<>();
            StringBuilder log = new StringBuilder();
            net.minecraft.world.level.chunk.BlockColumn column = new net.minecraft.world.level.chunk.BlockColumn() {
               public net.minecraft.world.level.block.state.BlockState getBlock(int y) {
                  if (set.containsKey(y)) return set.get(y);
                  net.minecraft.world.level.block.state.BlockState found = net.minecraft.world.level.block.Blocks.STONE.defaultBlockState();
                  for (String layer : a[5].split(",")) {
                     String[] parts = layer.split("@");
                     if (Integer.parseInt(parts[1]) > y) break;
                     found = net.minecraft.core.registries.BuiltInRegistries.BLOCK.getValue(Identifier.parse(parts[0])).defaultBlockState();
                  }
                  return found;
               }
               public void setBlock(int y, net.minecraft.world.level.block.state.BlockState b) {
                  set.put(y, b);
                  log.append(y).append(':').append(net.minecraft.core.registries.BuiltInRegistries.BLOCK.getKey(b.getBlock()).getPath()).append(' ');
               }
            };
            if (a[1].equals("eroded")) {
               var noise = new net.minecraft.world.level.levelgen.NoiseColumn(-64, 384);
               for (int y = -64; y < top; y++) {
                  var block = column.getBlock(y);
                  if (!block.getFluidState().isEmpty()) noise.setFluid(y, block);
                  else if (!block.isAir()) noise.setSolid(y);
               }
               state.materialSystem().surfaceExtensions().extendErodedBadlands(noise, x, z);
               for (int y = -64; y <= noise.topBlockY(); y++) {
                  if (noise.isSolid(y) && column.getBlock(y).isAir())
                     column.setBlock(y, net.minecraft.world.level.block.Blocks.STONE.defaultBlockState());
               }
            } else {
               Biome biome = registries.lookupOrThrow(Registries.BIOME).getOrThrow(ResourceKey.create(Registries.BIOME, Identifier.parse(a[7]))).value();
               state.materialSystem().surfaceExtensions().extendFrozenOcean(Integer.parseInt(a[6]), biome, column, x, z, top);
            }
            return log.toString().trim();
         }
         case "bnoise" -> {
            java.lang.reflect.Field field = Biome.class.getDeclaredField(a[1]);
            field.setAccessible(true);
            Object noise = field.get(null);
            java.lang.reflect.Method m = noise.getClass().getMethod("get", double.class, double.class);
            return f((Float) m.invoke(noise, d(a[2]), d(a[3])));
         }
         case "cold" -> {
            Biome biome = registries.lookupOrThrow(Registries.BIOME).getOrThrow(ResourceKey.create(Registries.BIOME, Identifier.parse(a[1]))).value();
            net.minecraft.core.BlockPos pos = new net.minecraft.core.BlockPos(Integer.parseInt(a[2]), Integer.parseInt(a[3]), Integer.parseInt(a[4]));
            return biome.coldEnoughToSnow(pos, 63) + " " + biome.shouldMeltFrozenOceanIcebergSlightly(pos, 63);
         }
         case "zoom" -> {
            // Each quart cell gets one of eight biomes by the parity of its coordinates, so the
            // answer pins down the cell.
            List<Holder.Reference<Biome>> eight = registries.lookupOrThrow(Registries.BIOME).listElements().limit(8).toList();
            net.minecraft.world.level.biome.BiomeManager manager = new net.minecraft.world.level.biome.BiomeManager(
               (qx, qy, qz) -> eight.get((qx & 1) | (qy & 1) << 1 | (qz & 1) << 2),
               net.minecraft.world.level.biome.BiomeManager.obfuscateSeed(Long.parseLong(a[1]))
            );
            int x = Integer.parseInt(a[2]), y = Integer.parseInt(a[3]), z = Integer.parseInt(a[4]);
            int index = eight.indexOf(manager.getBiome(new net.minecraft.core.BlockPos(x, y, z)));
            int bx = Math.floorDiv(x - 2, 4), by = Math.floorDiv(y - 2, 4), bz = Math.floorDiv(z - 2, 4);
            int qx = (bx & 1) == (index & 1) ? bx : bx + 1;
            int qy = (by & 1) == (index >> 1 & 1) ? by : by + 1;
            int qz = (bz & 1) == (index >> 2 & 1) ? bz : bz + 1;
            return qx + " " + qy + " " + qz;
         }
         case "noise" -> {
            Noise n = state.getOrCreateNoise(ResourceKey.create(Registries.NOISE, Identifier.parse(a[1])));
            return f(n.get(d(a[2]), d(a[3]), d(a[4])));
         }
         case "noise2" -> {
            Noise n = state.getOrCreateNoise(ResourceKey.create(Registries.NOISE, Identifier.parse(a[1])));
            return f(n.get(d(a[2]), d(a[3])));
         }
         case "nn" -> {
            Noise n = normal(a[1]).create(new XoroshiroRandomSource(Long.parseLong(a[2]), Long.parseLong(a[3])));
            return f(n.get(d(a[4]), d(a[5]), d(a[6])));
         }
         case "nn2" -> {
            Noise n = normal(a[1]).create(new XoroshiroRandomSource(Long.parseLong(a[2]), Long.parseLong(a[3])));
            return f(n.get(d(a[4]), d(a[5])));
         }
         case "nnlegacy" -> {
            Noise n = normal(a[1]).create(new LegacyRandomSource(Long.parseLong(a[2])));
            return f(n.get(d(a[3]), d(a[4]), d(a[5])));
         }
         case "nnnether" -> {
            Noise n = normal(a[1]).createForLegacyNetherBiome(new LegacyRandomSource(Long.parseLong(a[2])));
            return f(n.get(d(a[3]), d(a[4]), d(a[5])));
         }
         case "nnvol" -> {
            Noise n = normal(a[1]).create(new XoroshiroRandomSource(Long.parseLong(a[2]), Long.parseLong(a[3])));
            DensityVolume v = volume(a, 7);
            DensityBuffer b = DensityBuffer.createUnpooled(v.size());
            b.fill(0.0F);
            n.addToVolume(b, v, d(a[4]), d(a[5]), Float.parseFloat(a[6]));
            return buffer(b, v.size());
         }
         case "df" -> {
            return f(state.sampleBlockValueUncached(function(a[1]), i(a[2]), i(a[3]), i(a[4])));
         }
         case "dfc" -> {
            DensitySampler.Bound bound = state.samplersWithContext(SamplerContext.builder().enableCaches().build()).get(function(a[1]));
            return f(bound.sampleValue(i(a[2]), i(a[3]), i(a[4])));
         }
         case "dfv" -> {
            DensityVolume v = volume(a, 2);
            DensitySampler.Bound bound = state.samplersWithContext(SamplerContext.builder().enableCaches().build()).get(function(a[1]));
            try (ScopedDensityBuffer b = bound.sampleVolume(v)) {
               return buffer(b, v.size());
            }
         }
         case "climate" -> {
            Climate.TargetPoint p = state.createClimateSampler(SamplerContext.EMPTY_UNCACHED).sample(i(a[1]), i(a[2]), i(a[3]));
            return p.temperature() + " " + p.humidity() + " " + p.continentalness() + " " + p.erosion() + " " + p.depth() + " " + p.weirdness();
         }
         case "biome" -> {
            return biome(a);
         }
         case "biomefresh" -> {
            String[] result = new String[1];
            Thread t = new Thread(() -> result[0] = biome(a));
            t.start();
            t.join();
            return result[0];
         }
         case "rtree" -> {
            StringBuilder sb = new StringBuilder();
            dumpTree(treeRoot(), sb);
            return sb.toString().trim();
         }
         case "trace" -> {
            String[] result = new String[1];
            Thread t = new Thread(() -> {
               try {
                  result[0] = trace(a);
               } catch (Exception e) {
                  result[0] = "error " + e;
               }
            });
            t.start();
            t.join();
            return result[0];
         }
         default -> throw new IllegalArgumentException(a[0]);
      }
   }

   static String show(final Object v) {
      if (v == null) return "null";
      if (v instanceof net.minecraft.world.level.levelgen.Aquifer.FluidStatus st)
         return st.fluidLevel() + ":" + net.minecraft.core.registries.BuiltInRegistries.BLOCK.getKey(st.fluidType().getBlock()).getPath();
      if (v instanceof long[] l) return java.util.Arrays.toString(l);
      if (v instanceof int[] i) return java.util.Arrays.toString(i);
      if (v instanceof Object[] o) {
         StringBuilder sb = new StringBuilder("[");
         for (Object x : o) sb.append(show(x)).append(", ");
         return sb.append("]").toString();
      }
      if (v instanceof Double d) return dd(d);
      return v.toString();
   }

   /** The fluid picker vanilla's own generator built, read from it reflectively. */
   static net.minecraft.world.level.levelgen.Aquifer.FluidPicker fluidPicker() throws Exception {
      java.lang.reflect.Field field = net.minecraft.world.level.levelgen.NoiseBasedChunkGenerator.class.getDeclaredField("globalFluidPicker");
      field.setAccessible(true);
      @SuppressWarnings("unchecked")
      java.util.function.Supplier<net.minecraft.world.level.levelgen.Aquifer.FluidPicker> picker =
         (java.util.function.Supplier<net.minecraft.world.level.levelgen.Aquifer.FluidPicker>)field.get(generator);
      return picker.get();
   }

   static String biome(final String[] a) {
      Climate.TargetPoint p = new Climate.TargetPoint(
         Long.parseLong(a[1]), Long.parseLong(a[2]), Long.parseLong(a[3]), Long.parseLong(a[4]), Long.parseLong(a[5]), Long.parseLong(a[6])
      );
      return parameters.findValue(p).unwrapKey().orElseThrow().identifier().toString();
   }

   static final Map<Object, Integer> nodeIds = new java.util.IdentityHashMap<>();

   static Object treeRoot() throws Exception {
      java.lang.reflect.Field index = Climate.ParameterList.class.getDeclaredField("index");
      index.setAccessible(true);
      Object tree = index.get(parameters);
      java.lang.reflect.Field root = tree.getClass().getDeclaredField("root");
      root.setAccessible(true);
      return root.get(tree);
   }

   /** Writes the tree depth first; numbers every node in that order for {@link #trace}. */
   static void dumpTree(final Object node, final StringBuilder sb) throws Exception {
      nodeIds.putIfAbsent(node, nodeIds.size());
      if (node.getClass().getSimpleName().equals("Leaf")) {
         java.lang.reflect.Field space = node.getClass().getSuperclass().getDeclaredField("parameterSpace");
         space.setAccessible(true);
         Climate.Parameter[] ps = (Climate.Parameter[])space.get(node);
         java.lang.reflect.Field value = node.getClass().getDeclaredField("value");
         value.setAccessible(true);
         Object biome = value.get(node);
         List<com.mojang.datafixers.util.Pair<Climate.ParameterPoint, Holder<Biome>>> values = parameters.values();
         int found = -1;
         for (int k = 0; k < values.size(); k++) {
            Climate.ParameterPoint q = values.get(k).getFirst();
            Climate.Parameter[] qs = {
               q.temperature(), q.humidity(), q.continentalness(), q.erosion(), q.depth(), q.weirdness(), new Climate.Parameter(q.offset(), q.offset())
            };
            if (values.get(k).getSecond() == biome && java.util.Arrays.equals(qs, ps)) {
               found = k;
               break;
            }
         }
         sb.append("leaf ").append(found).append(';');
         return;
      }
      java.lang.reflect.Field children = node.getClass().getDeclaredField("children");
      children.setAccessible(true);
      Object[] kids = (Object[])children.get(node);
      sb.append("sub ").append(kids.length).append(';');
      for (Object kid : kids) dumpTree(kid, sb);
   }

   static String trace(final String[] a) throws Exception {
      if (nodeIds.isEmpty()) dumpTree(treeRoot(), new StringBuilder());
      Class<?> metricClass = Class.forName("net.minecraft.world.level.biome.Climate$DistanceMetric");
      java.lang.reflect.Method distance = Class.forName("net.minecraft.world.level.biome.Climate$RTree$Node").getDeclaredMethod("distance", long[].class);
      distance.setAccessible(true);
      StringBuilder sb = new StringBuilder();
      Object metric = java.lang.reflect.Proxy.newProxyInstance(metricClass.getClassLoader(), new Class<?>[]{metricClass}, (proxy, method, args) -> {
         long d = (Long)distance.invoke(args[0], args[1]);
         sb.append(nodeIds.get(args[0])).append(':').append(d).append(' ');
         return d;
      });
      Climate.TargetPoint p = new Climate.TargetPoint(
         Long.parseLong(a[1]), Long.parseLong(a[2]), Long.parseLong(a[3]), Long.parseLong(a[4]), Long.parseLong(a[5]), Long.parseLong(a[6])
      );
      java.lang.reflect.Field index = Climate.ParameterList.class.getDeclaredField("index");
      index.setAccessible(true);
      Object tree = index.get(parameters);
      java.lang.reflect.Method search = tree.getClass().getDeclaredMethod("search", Climate.TargetPoint.class, metricClass);
      Object found = search.invoke(tree, p, metric);
      return sb.toString().trim() + " -> " + ((Holder<?>)found).unwrapKey().orElseThrow().identifier();
   }

   static DensityVolume volume(final String[] a, final int at) {
      // DensityVolume(sizeX, sizeY, sizeZ, minX, minY, minZ, stepX, stepY, stepZ)
      return new DensityVolume(
         i(a[at + 3]), i(a[at + 4]), i(a[at + 5]), i(a[at]), i(a[at + 1]), i(a[at + 2]), i(a[at + 6]), i(a[at + 7]), i(a[at + 8])
      );
   }

   static String buffer(final DensityBuffer b, final int size) {
      StringBuilder sb = new StringBuilder();
      for (int k = 0; k < size; k++) {
         if (k > 0) sb.append(' ');
         sb.append(Integer.toHexString(Float.floatToRawIntBits(b.get(k))));
      }
      return sb.toString();
   }

   static NormalNoise normal(final String json) {
      return NormalNoise.DIRECT_CODEC.parse(ops, JsonParser.parseString(json)).getOrThrow();
   }

   static DensityFunction function(final String json) {
      return parsed.computeIfAbsent(json, j -> DensityFunction.CODEC.parse(ops, JsonParser.parseString(j)).getOrThrow());
   }

   static double d(final String s) {
      return Double.parseDouble(s);
   }

   static int i(final String s) {
      return Integer.parseInt(s);
   }

   static String f(final float v) {
      return Integer.toHexString(Float.floatToRawIntBits(v));
   }

   /** A double as its value and its bits. */
   static String dd(final double v) {
      return v + "/" + Long.toHexString(Double.doubleToRawLongBits(v));
   }
}
