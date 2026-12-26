import java.lang.reflect.Field;
import java.util.ArrayList;
import java.util.Comparator;
import java.util.HashMap;
import java.util.function.Supplier;
import java.util.List;
import java.util.Map;
import java.util.TreeMap;
import net.minecraft.SharedConstants;
import net.minecraft.core.Holder;
import net.minecraft.core.RegistryAccess;
import net.minecraft.core.registries.BuiltInRegistries;
import net.minecraft.core.registries.Registries;
import net.minecraft.resources.Identifier;
import net.minecraft.resources.ResourceKey;
import net.minecraft.server.Bootstrap;
import net.minecraft.util.RandomSource;
import net.minecraft.world.level.levelgen.PositionalRandomFactory;
import net.minecraft.world.level.levelgen.WorldgenRandom;
import net.minecraft.world.level.levelgen.XoroshiroRandomSource;
import net.minecraft.world.level.levelgen.structure.BoundingBox;
import net.minecraft.world.level.ChunkPos;
import net.minecraft.world.level.Level;
import net.minecraft.world.level.LevelHeightAccessor;
import net.minecraft.world.level.StructureManager;
import net.minecraft.world.level.biome.MultiNoiseBiomeSource;
import net.minecraft.world.level.biome.MultiNoiseBiomeSourceParameterLists;
import net.minecraft.world.level.chunk.ProtoChunk;
import net.minecraft.world.level.chunk.UpgradeData;
import net.minecraft.world.level.levelgen.NoiseBasedChunkGenerator;
import net.minecraft.world.level.levelgen.NoiseGeneratorSettings;
import net.minecraft.world.level.levelgen.RandomState;
import net.minecraft.world.level.levelgen.WorldOptions;
import net.minecraft.world.level.levelgen.structure.Structure;
import net.minecraft.world.level.levelgen.structure.StructureStart;
import net.minecraft.world.level.levelgen.structure.pieces.StructurePieceSerializationContext;
import net.minecraft.world.level.levelgen.structure.templatesystem.StructureTemplateManager;

/**
 * Records where vanilla structures start and what they are made of. See the README.
 */
public final class StructureProbe {
   static RegistryAccess access;
   /** The same registries, under the name the fake level's helpers use. */
   static RegistryAccess registries;
   static net.minecraft.server.packs.resources.ResourceManager resources;
   static NoiseBasedChunkGenerator generator;
   static StructureTemplateManager templates;
   /** The real generator and the fake level use the same dimension. */
   static final boolean NETHER = "the_nether".equals(System.getenv("PROBE_DIMENSION"));
   static final boolean END = "the_end".equals(System.getenv("PROBE_DIMENSION"));
   static final int BOTTOM = END || NETHER ? 0 : -64;
   /** One above the highest block. */
   static final int TOP = END || NETHER ? 256 : 320;
   static final int SEA = END ? 0 : NETHER ? 32 : 63;
   static ResourceKey<Level> dimension() { return END ? Level.END : NETHER ? Level.NETHER : Level.OVERWORLD; }
   static final LevelHeightAccessor HEIGHT = LevelHeightAccessor.create(BOTTOM, TOP - BOTTOM);

   public static void main(final String[] args) throws Exception {
      SharedConstants.tryDetectVersion();
      Bootstrap.bootStrap();
      // Bind the vanilla data pack's tags to the built-in registries, as a server does on start.
      resources = new net.minecraft.server.packs.resources.MultiPackResourceManager(
         net.minecraft.server.packs.PackType.SERVER_DATA, List.of(net.minecraft.server.packs.repository.ServerPacksSource.createVanillaPackSource().fullResources()));
      var builtin = RegistryAccess.fromRegistryOfRegistries(BuiltInRegistries.REGISTRY);
      net.minecraft.tags.TagLoader.loadTagsForExistingRegistries(resources, builtin)
         .forEach(net.minecraft.core.Registry.PendingTags::apply);
      net.minecraft.world.level.block.Block.BLOCK_STATE_REGISTRY.forEach(net.minecraft.world.level.block.state.BlockBehaviour.BlockStateBase::initCache);
      var world = net.minecraft.resources.RegistryDataLoader.load(
         resources, builtin.listRegistries().toList(), net.minecraft.resources.RegistryDataLoader.WORLD_REGISTRIES, Runnable::run).join();
      List<net.minecraft.core.Registry<?>> all = new ArrayList<>();
      builtin.registries().forEach(e -> all.add(e.value()));
      world.registries().forEach(e -> all.add(e.value()));
      access = new RegistryAccess.ImmutableRegistryAccess(all);
      registries = access;
      // Vaults load their trial key item when their first block entity is made.
      net.minecraft.core.registries.BuiltInRegistries.DATA_COMPONENT_INITIALIZERS.build(access)
         .forEach(net.minecraft.core.component.DataComponentInitializers.PendingComponents::apply);
      Holder<NoiseGeneratorSettings> settings = access.lookupOrThrow(Registries.NOISE_SETTINGS).getOrThrow(END ? NoiseGeneratorSettings.END : NETHER ? NoiseGeneratorSettings.NETHER : NoiseGeneratorSettings.OVERWORLD);
      var biomeSource = END ? net.minecraft.world.level.biome.TheEndBiomeSource.create(access.lookupOrThrow(Registries.BIOME))
         : MultiNoiseBiomeSource.createFromPreset(
         access.lookupOrThrow(Registries.MULTI_NOISE_BIOME_SOURCE_PARAMETER_LIST).getOrThrow(NETHER ? MultiNoiseBiomeSourceParameterLists.NETHER : MultiNoiseBiomeSourceParameterLists.OVERWORLD));
      generator = new NoiseBasedChunkGenerator(biomeSource, settings);
      var storage = net.minecraft.world.level.storage.LevelStorageSource.createDefault(java.nio.file.Path.of("probe-saves")).createAccess("empty");
      templates = new StructureTemplateManager(resources, storage, net.minecraft.util.datafix.DataFixers.getDataFixer(), access.lookupOrThrow(Registries.BLOCK));
      switch (args[0]) {
         case "order" -> order();
         case "info" -> {
            var flat = flat(new Fake("bedrock", "minecraft:plains", new StringBuilder()));
            System.out.println("dimension " + dimension().identifier() + " " + generator.generatorSettings().unwrapKey());
            System.out.println("generator " + generator.getMinY() + " " + generator.getGenDepth() + " " + generator.getSeaLevel());
            System.out.println("flat " + flat.getMinY() + " " + flat.getGenDepth() + " " + flat.getSeaLevel());
         }
         case "starts" -> starts(Long.parseLong(args[1]), Integer.parseInt(args[2]), Integer.parseInt(args[3]), Integer.parseInt(args[4]), Integer.parseInt(args[5]),
            args.length > 6 && !args[6].equals("all") ? List.of(args[6].split(",")) : List.of(), args.length > 7 && args[7].equals("pieces"));
         case "candidates" -> candidates(Long.parseLong(args[1]), args[2], Integer.parseInt(args[3]));
         case "rings" -> rings(args[1], java.util.Arrays.stream(args).skip(2).mapToLong(Long::parseLong).toArray());
         case "heights" -> heights(Long.parseLong(args[1]), Integer.parseInt(args[2]), Integer.parseInt(args[3]));
         case "columns" -> columns(Long.parseLong(args[1]), args);
         case "biomes" -> biomes(Long.parseLong(args[1]), Integer.parseInt(args[2]), Integer.parseInt(args[3]));
         case "biomeat" -> {
            RandomState random = RandomState.createForTesting(access.lookupOrThrow(Registries.NOISE), Long.parseLong(args[1]), generator.generatorSettings().value());
            var resolver = generator.getBiomeSource().createUncachedResolver(random);
            for (int i = 2; i < args.length; i++) {
               String[] at = args[i].split(",");
               int x = Integer.parseInt(at[0]), y = Integer.parseInt(at[1]), z = Integer.parseInt(at[2]);
               System.out.println("biome " + args[1] + " " + x + " " + y + " " + z + " " + resolver.getNoiseBiome(x, y, z).getRegisteredName());
            }
         }
         case "rotations" -> rotations();
         case "blackstone" -> blackstone();
         case "density" -> density();
         case "shuffle" -> shuffle(Long.parseLong(args[1]), Integer.parseInt(args[2]), Integer.parseInt(args[3]), Integer.parseInt(args[4]), Integer.parseInt(args[5]));
         case "place" -> {
            String selected = System.getenv("PROBE_PIECE");
            String[] seeds = args[2].split("\\.\\.");
            for (long seed = Long.parseLong(seeds[0]); seed <= Long.parseLong(seeds[seeds.length - 1]); seed++) {
               for (String piece : selected == null ? new String[] { "" } : selected.split(",")) {
                  place(args[1], seed, Integer.parseInt(args[3]), Integer.parseInt(args[4]), args[5], args[6], false, piece);
               }
            }
         }
         case "draws" -> {
            // One seed, or `first..last` for each seed of a range.
            String[] seeds = args[2].split("\\.\\.");
            for (long seed = Long.parseLong(seeds[0]); seed <= Long.parseLong(seeds[seeds.length - 1]); seed++) {
               draws(args[1], seed, Integer.parseInt(args[3]), Integer.parseInt(args[4]), args[5]);
            }
         }
         case "spawn" -> spawn(args[1], Integer.parseInt(args[2]));
         case "decorate" -> place(args[1], Long.parseLong(args[2]), Integer.parseInt(args[3]), Integer.parseInt(args[4]), args[5], args[6], true, "");
         default -> throw new IllegalArgumentException(args[0]);
      }
   }

   /** The ordered positions of every start in a concentric ring set. */
   static void rings(final String name, final long[] seeds) {
      var sets = access.lookupOrThrow(Registries.STRUCTURE_SET);
      var set = sets.getOrThrow(ResourceKey.create(Registries.STRUCTURE_SET, Identifier.parse(name))).value();
      var rings = (net.minecraft.world.level.levelgen.structure.placement.ConcentricRingsStructurePlacement)set.placement();
      for (long seed : seeds) {
         RandomState random = RandomState.createForTesting(access.lookupOrThrow(Registries.NOISE), seed, generator.generatorSettings().value());
         var state = generator.createState(sets, random, seed);
         for (var pos : state.getRingPositionsFor(rings)) {
            System.out.println("ring " + seed + " " + name + " " + pos.x() + " " + pos.z());
         }
      }
   }

   /** Tests every candidate from a square of placement cells, before biome and terrain checks. */
   static void candidates(final long seed, final String name, final int radius) {
      RandomState random = RandomState.createForTesting(access.lookupOrThrow(Registries.NOISE), seed, generator.generatorSettings().value());
      var sets = access.lookupOrThrow(Registries.STRUCTURE_SET);
      var state = generator.createState(sets, random, seed);
      var set = sets.getOrThrow(ResourceKey.create(Registries.STRUCTURE_SET, Identifier.parse(name))).value();
      var spread = (net.minecraft.world.level.levelgen.structure.placement.RandomSpreadStructurePlacement)set.placement();
      for (int z = -radius; z <= radius; z++) for (int x = -radius; x <= radius; x++) {
         var chunk = spread.getPotentialStructureChunk(seed, x * spread.spacing(), z * spread.spacing());
         System.out.println("candidate " + seed + " " + name + " " + chunk.x() + " " + chunk.z()
            + " " + spread.isStructureChunk(state, chunk.x(), chunk.z()));
      }
   }

   /** Density around a fixed rectangular piece or one point where two pieces meet. */
   static void density() {
      var region = new BoundingBox(-64, -64, -64, 64, 64, 64);
      var footprint = new BoundingBox(0, 0, 0, 3, 5, 4);
      for (String name : List.of("BEARD_THIN", "BEARD_BOX", "BURY", "ENCAPSULATE", "junction")) {
         net.minecraft.world.level.levelgen.Beardifier density;
         if (name.equals("junction")) {
            var junction = new net.minecraft.world.level.levelgen.structure.pools.JigsawJunction(
               0, 2, 0, 1, net.minecraft.world.level.levelgen.structure.pools.StructureTemplatePool.Projection.RIGID);
            density = new net.minecraft.world.level.levelgen.Beardifier(List.of(), List.of(junction), region);
         } else {
            var mode = net.minecraft.world.level.levelgen.structure.TerrainAdjustment.valueOf(name);
            var piece = new net.minecraft.world.level.levelgen.Beardifier.Rigid(footprint, mode, 2);
            density = new net.minecraft.world.level.levelgen.Beardifier(List.of(piece), List.of(), region);
         }
         var context = net.minecraft.world.level.levelgen.densityfunction.SamplerContext.EMPTY_UNCACHED;
         for (int x = -15; x <= 16; x++) for (int y = -15; y <= 18; y++) for (int z : new int[] {-7, -1, 0, 2, 5, 12}) {
            System.out.println(name + " " + x + " " + y + " " + z + " " + density.sampleValue(context, x, y, z));
         }
      }
   }

   /** Every structure in the registry's order, with its decoration step: `step index id`. */
   static void order() {
      Map<Integer, List<String>> steps = new TreeMap<>();
      var registry = access.lookupOrThrow(Registries.STRUCTURE);
      for (Structure structure : registry) {
         steps.computeIfAbsent(structure.step().ordinal(), s -> new ArrayList<>()).add(registry.getKey(structure).toString());
      }
      steps.forEach((step, names) -> {
         for (int i = 0; i < names.size(); i++) System.out.println(step + " " + i + " " + names.get(i));
      });
   }

   /**
    * The structure starts vanilla gives each chunk of a box for a seed: an `area` line saying what was asked,
    * then one `start` line each, with its box, and with `pieces` a `tag` line and an `nbt` line holding the NBT
    * vanilla would save. `only` keeps structures whose id contains one of its entries.
    */
   static void starts(final long seed, final int x1, final int z1, final int x2, final int z2, final List<String> only, final boolean pieces) {
      RandomState random = RandomState.createForTesting(access.lookupOrThrow(Registries.NOISE), seed, generator.generatorSettings().value());
      var allSets = access.lookupOrThrow(Registries.STRUCTURE_SET);
      var state = generator.createState(allSets, random, seed);
      var manager = new StructureManager(null, new WorldOptions(seed, true, false), null);
      var registry = access.lookupOrThrow(Registries.STRUCTURE);
      var plains = access.lookupOrThrow(Registries.BIOME).getOrThrow(net.minecraft.world.level.biome.Biomes.PLAINS);
      net.minecraft.core.IdMapper<Holder<net.minecraft.world.level.biome.Biome>> biomes = new net.minecraft.core.IdMapper<>();
      access.lookupOrThrow(Registries.BIOME).listElements().forEach(biomes::add);
      var factory = new net.minecraft.world.level.chunk.PalettedContainerFactory(
         net.minecraft.world.level.chunk.Strategy.createForBlockStates(net.minecraft.world.level.block.Block.BLOCK_STATE_REGISTRY),
         net.minecraft.world.level.block.Blocks.AIR.defaultBlockState(), null,
         plains, net.minecraft.world.level.chunk.Strategy.createForNoiseBiomes(biomes), null,
            net.minecraft.world.level.chunk.Strategy.createForBiomes(biomes), null);
      var context = new StructurePieceSerializationContext(access, templates);
      System.out.println("area " + x1 + " " + z1 + " " + x2 + " " + z2 + (only.isEmpty() ? "" : " " + String.join(",", only)));
      for (int cz = z1; cz <= z2; cz++) {
         for (int cx = x1; cx <= x2; cx++) {
            ChunkPos pos = new ChunkPos(cx, cz);
            ProtoChunk chunk = new ProtoChunk(pos, UpgradeData.EMPTY, HEIGHT, factory, null);
            generator.createStructures(access, state, manager, chunk, templates, dimension()).join();
            for (Map.Entry<Structure, StructureStart> entry : chunk.getAllStarts().entrySet()) {
               String id = registry.getKey(entry.getKey()).toString();
               if (!only.isEmpty() && only.stream().noneMatch(id::contains)) continue;
               StructureStart start = entry.getValue();
               var box = start.getBoundingBox();
               System.out.println("start " + seed + " " + id + " " + cx + " " + cz + " " + box.minX() + " " + box.minY() + " " + box.minZ()
                  + " " + box.maxX() + " " + box.maxY() + " " + box.maxZ() + " " + start.getPieces().size());
               if (pieces) {
                  var tag = start.createTag(context, pos);
                  System.out.println("tag " + tag);
                  System.out.println("nbt " + hex(tag));
               }
            }
         }
      }
   }

   /**
    * The generator's own estimate of the ground at scattered columns, which structure starts use before any
    * terrain exists: `height seed x z WORLD_SURFACE_WG OCEAN_FLOOR_WG`. Columns are drawn within `spread`
    * blocks of the origin, the first half on a 4 block lattice.
    */
   static void heights(final long seed, final int count, final int spread) {
      RandomState random = RandomState.createForTesting(access.lookupOrThrow(Registries.NOISE), seed, generator.generatorSettings().value());
      RandomSource pick = new XoroshiroRandomSource(seed ^ 0x5eed);
      for (int i = 0; i < count; i++) {
         int x = pick.nextInt(spread * 2) - spread;
         int z = pick.nextInt(spread * 2) - spread;
         if (i < count / 2) { x &= ~3; z &= ~3; }
         int surface = generator.getFirstFreeHeight(x, z, net.minecraft.world.level.levelgen.Heightmap.Types.WORLD_SURFACE_WG, HEIGHT, random);
         int floor = generator.getFirstFreeHeight(x, z, net.minecraft.world.level.levelgen.Heightmap.Types.OCEAN_FLOOR_WG, HEIGHT, random);
         System.out.println("height " + seed + " " + x + " " + z + " " + surface + " " + floor);
      }
   }

   /** The generator's estimate of whole columns, `x,z` each: runs of `block*count` from the bottom of the world. */
   static void columns(final long seed, final String[] args) {
      RandomState random = RandomState.createForTesting(access.lookupOrThrow(Registries.NOISE), seed, generator.generatorSettings().value());
      for (int i = 2; i < args.length; i++) {
         String[] at = args[i].split(",");
         int x = Integer.parseInt(at[0]), z = Integer.parseInt(at[1]);
         var column = generator.getBaseColumn(x, z, HEIGHT, random);
         StringBuilder sb = new StringBuilder("column " + seed + " " + x + " " + z + " ");
         String last = null;
         int run = 0;
         for (int y = BOTTOM; y < TOP; y++) {
            String name = column.isSolid(y) ? (END ? "minecraft:end_stone" : NETHER ? "minecraft:netherrack" : "minecraft:stone") : describe(column.getBlock(y));
            if (name.equals(last)) { run++; continue; }
            if (last != null) sb.append(last).append('*').append(run).append(',');
            last = name;
            run = 1;
         }
         sb.append(last).append('*').append(run);
         System.out.println(sb);
      }
   }

   /** The biome source's answer at scattered quart cells: `biome seed qx qy qz id`. */
   static void biomes(final long seed, final int count, final int spread) {
      RandomState random = RandomState.createForTesting(access.lookupOrThrow(Registries.NOISE), seed, generator.generatorSettings().value());
      RandomSource pick = new XoroshiroRandomSource(seed ^ 0xb10e);
      var resolver = generator.getBiomeSource().createUncachedResolver(random);
      for (int i = 0; i < count; i++) {
         int x = pick.nextInt(spread * 2) - spread, y = pick.nextInt(96) - 16, z = pick.nextInt(spread * 2) - spread;
         var biome = resolver.getNoiseBiome(x, y, z);
         System.out.println("biome " + seed + " " + x + " " + y + " " + z + " " + biome.getRegisteredName());
      }
   }

   /**
    * Every block state turned and mirrored: `id quarter half three-quarters left-right front-back`, as state
    * ids. Templates turn their blocks this way.
    */
   static void rotations() {
      var states = net.minecraft.world.level.block.Block.BLOCK_STATE_REGISTRY;
      for (var state : states) {
         StringBuilder sb = new StringBuilder("rotation ").append(states.getId(state));
         for (var rotation : List.of(net.minecraft.world.level.block.Rotation.CLOCKWISE_90, net.minecraft.world.level.block.Rotation.CLOCKWISE_180,
               net.minecraft.world.level.block.Rotation.COUNTERCLOCKWISE_90)) {
            sb.append(' ').append(states.getId(state.rotate(rotation)));
         }
         for (var mirror : List.of(net.minecraft.world.level.block.Mirror.LEFT_RIGHT, net.minecraft.world.level.block.Mirror.FRONT_BACK)) {
            sb.append(' ').append(states.getId(state.mirror(mirror)));
         }
         System.out.println(sb);
      }
   }

   /**
    * What the processor of a Nether ruined portal makes of every block state: `blackstone id id`, for the
    * states it changes. Each state goes through with three different randoms, and a state whose result
    * depends on them is printed as `blackstone id varies`.
    */
   static void blackstone() {
      var states = net.minecraft.world.level.block.Block.BLOCK_STATE_REGISTRY;
      var processor = net.minecraft.world.level.levelgen.structure.templatesystem.BlackstoneReplaceProcessor.INSTANCE;
      var pos = new net.minecraft.core.BlockPos(3, 40, 5);
      for (var state : states) {
         var info = new net.minecraft.world.level.levelgen.structure.templatesystem.StructureTemplate.StructureBlockInfo(pos, state, null);
         java.util.Set<Integer> results = new java.util.TreeSet<>();
         for (long seed = 0; seed < 3; seed++) {
            var settings = new net.minecraft.world.level.levelgen.structure.templatesystem.StructurePlaceSettings().setRandom(RandomSource.create(seed));
            results.add(states.getId(processor.processBlock(null, pos, pos, pos, info, settings).state()));
         }
         if (results.size() > 1) System.out.println("blackstone " + states.getId(state) + " varies");
         else if (results.iterator().next() != states.getId(state)) System.out.println("blackstone " + states.getId(state) + " " + results.iterator().next());
      }
   }

   /**
    * A random made from a seed and a block, as a level's seed and a position make one: its first draws, and
    * the numbers below `count` as vanilla shuffles them with it.
    */
   static void shuffle(final long seed, final int x, final int y, final int z, final int count) {
      RandomSource random = RandomSource.create(seed).forkPositional().at(x, y, z);
      System.out.println("draws " + random.nextInt(1000) + " " + random.nextInt(1000) + " " + random.nextLong());
      random = RandomSource.create(seed).forkPositional().at(x, y, z);
      var list = new it.unimi.dsi.fastutil.objects.ObjectArrayList<Integer>();
      for (int i = 0; i < count; i++) list.add(i);
      net.minecraft.util.Util.shuffle(list, random);
      System.out.println("shuffled " + list + " then " + random.nextInt(1000));
   }

   /** A tag as the bytes of an unnamed binary NBT file, in hex. */
   static String hex(final net.minecraft.nbt.CompoundTag tag) {
      var bytes = new java.io.ByteArrayOutputStream();
      try (var output = new java.io.DataOutputStream(bytes)) {
         net.minecraft.nbt.NbtIo.write(tag, output);
      } catch (java.io.IOException error) {
         throw new java.io.UncheckedIOException(error);
      }
      return java.util.HexFormat.of().formatHex(bytes.toByteArray());
   }

   /** A flat generator over the first column of a fake level's terrain, so starts see the same ground. */
   static net.minecraft.world.level.levelgen.FlatLevelSource flat(final Fake fake) {
      List<net.minecraft.world.level.levelgen.flat.FlatLayerInfo> layers = new ArrayList<>();
      int run = 0;
      for (int i = 0; i < fake.layers.size(); i++) {
         run++;
         if (i + 1 == fake.layers.size() || fake.layers.get(i + 1).getBlock() != fake.layers.get(i).getBlock()) {
            layers.add(new net.minecraft.world.level.levelgen.flat.FlatLayerInfo(run, fake.layers.get(i).getBlock()));
            run = 0;
         }
      }
      var settings = new net.minecraft.world.level.levelgen.flat.FlatLevelGeneratorSettings(java.util.Optional.empty(), fake.biome, List.of())
         .withBiomeAndLayers(layers, java.util.Optional.empty(), fake.biome);
      // The estimate a start asks for follows the boxes of other columns too.
      return new net.minecraft.world.level.levelgen.FlatLevelSource(settings) {
         // What the Nether's own generator answers, so a start measures the same world.
         // `PROBE_DEPTH` and `PROBE_SEA` change them, to show what a start takes from each.
         @Override public int getMinY() { return BOTTOM; }
         @Override public int getGenDepth() { return END || NETHER ? Integer.parseInt(System.getenv().getOrDefault("PROBE_DEPTH", "128")) : super.getGenDepth(); }
         @Override public int getSeaLevel() { return END || NETHER ? Integer.parseInt(System.getenv().getOrDefault("PROBE_SEA", Integer.toString(SEA))) : super.getSeaLevel(); }
         @Override public int getFirstFreeHeight(int x, int z, net.minecraft.world.level.levelgen.Heightmap.Types type, LevelHeightAccessor height, RandomState state) {
            for (int y = TOP - 1; y >= BOTTOM; y--) {
               if (type.isOpaque().test(fake.layer(x, y, z))) return y + 1;
            }
            return BOTTOM;
         }
         @Override public net.minecraft.world.level.levelgen.NoiseColumn getBaseColumn(int x, int z, LevelHeightAccessor height, RandomState state) {
            var column = new net.minecraft.world.level.levelgen.NoiseColumn(BOTTOM, TOP - BOTTOM);
            for (int i = 0; i < column.sizeY(); i++) {
               var block = fake.layer(x, i + BOTTOM, z);
               if (block.liquid()) column.setFluid(i + BOTTOM, block);
               else if (!block.isAir()) column.setSolid(i + BOTTOM);
            }
            return column;
         }
      };
   }

   /**
    * Has vanilla start `structure` in chunk `cx cz` of a flat world made of `terrain` and place it on a fake level
    * of that terrain. `chunks` lists the chunks to place in, in order, as `x:z,x:z`, or `all` for every chunk its
    * box touches. Each chunk gets the box and the random its decoration would hand the structure. With
    * `decorate` the chunks go through vanilla's own decoration instead, which finds the box and seed itself.
    * `PROBE_TRACE=1` prints every draw, read and write; `PROBE_BIOME` picks the biome.
    * `PROBE_PIECE` limits direct placement to the numbered piece in the start, starting at zero.
    */
   static void place(final String name, final long seed, final int cx, final int cz, final String terrain, final String chunks, final boolean decorate, final String selection) throws Exception {
      StringBuilder log = new StringBuilder();
      String biomeName = System.getenv().getOrDefault("PROBE_BIOME", "minecraft:plains");
      Fake fake = new Fake(terrain, biomeName, log);
      String difficulty = System.getenv().getOrDefault("PROBE_DIFFICULTY", "normal");
      String brightness = System.getenv().getOrDefault("PROBE_BRIGHTNESS", "0");
      System.out.println("run " + name + " " + seed + " " + cx + " " + cz + " | " + terrain + " | " + biomeName +
         (difficulty.equals("normal") && brightness.equals("0") ? "" : " | " + difficulty + " | " + brightness));
      if (END || NETHER) System.out.println("dimension " + dimension().identifier().getPath());
      fake.seed = seed;
      worldSeed = seed;
      fake.quiet = !System.getenv().containsKey("PROBE_TRACE");
      var flat = flat(fake);
      RandomState randomState = RandomState.createForTesting(access.lookupOrThrow(Registries.NOISE), seed, generator.generatorSettings().value());
      var registry = access.lookupOrThrow(Registries.STRUCTURE);
      var holder = registry.getOrThrow(ResourceKey.create(Registries.STRUCTURE, Identifier.parse(name)));
      Structure structure = holder.value();
      ChunkPos origin = new ChunkPos(cx, cz);
      StructureStart start = structure.generate(holder, dimension(), access, flat, flat.getBiomeSource(), randomState.createClimateSampler(net.minecraft.world.level.levelgen.densityfunction.SamplerContext.EMPTY_UNCACHED), randomState, templates, seed, origin, HEIGHT, biome -> true);
      var context = new StructurePieceSerializationContext(access, templates);
      if (start == null) {
         System.out.println("start none");
         return;
      }
      System.out.println("tag " + start.createTag(context, origin));
      System.out.println("nbt " + hex(start.createTag(context, origin)));
      if (chunks.equals("none")) {
         System.out.println("nbt after " + hex(start.createTag(context, origin)));
         return;
      }
      // Where the structure comes in its step, which seeds it.
      int index = 0;
      for (Structure other : registry) {
         if (other == structure) break;
         if (other.step() == structure.step()) index++;
      }
      net.minecraft.world.level.WorldGenLevel level = fakeLevel(fake);
      var manager = new StructureManager(level, new WorldOptions(seed, true, false), null) {
         @Override public List<StructureStart> startsForStructure(int x, int z, java.util.function.Predicate<Structure> wanted) {
            return wanted.test(structure) ? List.of(start) : List.of();
         }
         @Override public List<StructureStart> startsForStructure(int x, int z, Structure wanted) {
            return wanted == structure ? List.of(start) : List.of();
         }
      };
      List<ChunkPos> targets = new ArrayList<>();
      var piece = selection.isEmpty() ? null : start.getPieces().get(Integer.parseInt(selection));
      if (piece != null) System.out.println("selected " + selection + " " + piece.createTag(context));
      BoundingBox whole = piece == null ? start.getBoundingBox() : piece.getBoundingBox();
      if (chunks.equals("guardian-spawns")) {
         // Present the same start on either side so vanilla must test its bounds.
         var references = new StructureManager(level, new WorldOptions(seed, true, false), null) {
            @Override public Map<Structure, it.unimi.dsi.fastutil.longs.LongSet> getAllStructuresAt(int x, int y, int z) {
               return Map.of(structure, it.unimi.dsi.fastutil.longs.LongSets.singleton(origin.pack()));
            }
            @Override public void fillStartsForStructure(Structure wanted, it.unimi.dsi.fastutil.longs.LongSet roots,
                  java.util.function.Consumer<StructureStart> accept) {
               if (wanted == structure) accept.accept(start);
            }
         };
         for (var direction : net.minecraft.core.Direction.values()) {
            var centre = whole.getCenter();
            int depth = switch (direction) {
               case DOWN -> centre.getY() - whole.minY();
               case UP -> whole.maxY() - centre.getY();
               case NORTH -> centre.getZ() - whole.minZ();
               case SOUTH -> whole.maxZ() - centre.getZ();
               case WEST -> centre.getX() - whole.minX();
               case EAST -> whole.maxX() - centre.getX();
            };
            for (int offset = 0; offset <= 1; offset++) {
               var pos = centre.relative(direction, depth + offset);
               var monsters = flat.getMobsAt(serverLevel(), references, net.minecraft.world.entity.MobCategory.MONSTER, pos);
               boolean guardian = monsters.unwrap().stream().anyMatch(row ->
                  row.value().type() == net.minecraft.world.entity.EntityTypes.GUARDIAN);
               boolean axolotlsEmpty = flat.getMobsAt(serverLevel(), references, net.minecraft.world.entity.MobCategory.AXOLOTLS, pos).isEmpty();
               boolean undergroundEmpty = flat.getMobsAt(serverLevel(), references, net.minecraft.world.entity.MobCategory.UNDERGROUND_WATER_CREATURE, pos).isEmpty();
               System.out.println("boundary " + pos.getX() + " " + pos.getY() + " " + pos.getZ() + " " + guardian + " " + axolotlsEmpty + " " + undergroundEmpty);
            }
         }
         return;
      }
      if (chunks.equals("first")) {
         targets.add(new ChunkPos(whole.minX() >> 4, whole.minZ() >> 4));
      } else if (chunks.equals("all")) {
         for (int x = whole.minX() >> 4; x <= whole.maxX() >> 4; x++) for (int z = whole.minZ() >> 4; z <= whole.maxZ() >> 4; z++) targets.add(new ChunkPos(x, z));
      } else {
         for (String chunk : chunks.split(",")) {
            String[] at = chunk.split(":");
            targets.add(new ChunkPos(Integer.parseInt(at[0]), Integer.parseInt(at[1])));
         }
      }
      for (ChunkPos target : targets) {
         log.append("chunk ").append(target.x()).append(' ').append(target.z()).append('\n');
         for (int dx = -1; dx <= 1; dx++) for (int dz = -1; dz <= 1; dz++) fake.chunk(target.x() + dx, target.z() + dz);
         // The level's own random, as a chunk's decoration has it: one per chunk, from the world seed.
         RandomSource region = randomState.getOrCreateRandomFactory(Identifier.withDefaultNamespace("worldgen_region_random"))
            .at(target.getMinBlockX(), 0, target.getMinBlockZ());
         fake.levelRandom = fake.quiet ? region : new Recording(region, log, "level ");
         if (System.getenv().containsKey("PROBE_SETTINGS")) settings(start, log, true);
         try {
            if (decorate) {
               flat.applyBiomeDecoration(level, fake.chunk(target.x(), target.z()), manager);
            } else {
               WorldgenRandom inner = new WorldgenRandom(new XoroshiroRandomSource(0));
               long decoration = inner.setDecorationSeed(seed, target.getMinBlockX(), target.getMinBlockZ());
               inner.setFeatureSeed(decoration, index, structure.step().ordinal());
               RandomSource random = fake.quiet ? inner : new Recording(inner, log, "");
               BoundingBox box = System.getenv().containsKey("PROBE_WHOLE") ? BoundingBox.infinite()
                  : new BoundingBox(target.getMinBlockX(), BOTTOM, target.getMinBlockZ(), target.getMaxBlockX(), TOP - 1, target.getMaxBlockZ());
               if (piece == null) start.placeInChunk(level, manager, flat, random, box, target);
               else piece.postProcess(level, manager, flat, random, box, target, start.getPieces().getFirst().getBoundingBox().getCenter());
            }
         } catch (RuntimeException e) {
            System.out.print(log);
            Throwable cause = e;
            while (cause.getCause() != null) cause = cause.getCause();
            System.out.println("failed: " + cause);
            for (var frame : cause.getStackTrace()) System.out.println("  at " + frame);
            return;
         }
         if (System.getenv().containsKey("PROBE_SETTINGS")) settings(start, log, false);
         log.append("tag after ").append(start.createTag(context, origin)).append('\n');
         log.append("nbt after ").append(hex(start.createTag(context, origin))).append('\n');
      }
      for (String entity : fake.entities) log.append("final entity ").append(entity).append('\n');
      for (String tick : fake.ticks) log.append("final tick ").append(tick).append('\n');
      finals(fake, log);
      System.out.print(log);
   }

   /** Where a start's own random draws are written while `draws` runs. */
   /**
    * A mob as a structure spawns it, `count` times over, each with the level's own random seeded with the
    * turn's number: every draw it makes from that random, then what it saves, under whatever it rides.
    */
   static void spawn(final String name, final int count) throws Exception {
      var type = BuiltInRegistries.ENTITY_TYPE.getValue(Identifier.parse(name));
      var reason = net.minecraft.world.entity.EntitySpawnReason.STRUCTURE;
      String biomeName = System.getenv().getOrDefault("PROBE_BIOME", "minecraft:plains");
      System.out.println("mob " + name + " " + biomeName);
      for (int turn = 0; turn < count; turn++) {
         StringBuilder log = new StringBuilder();
         Fake fake = new Fake("bedrock,stone*90,gravel*3,water*33", biomeName, log);
         fake.levelRandom = new Recording(new net.minecraft.world.level.levelgen.XoroshiroRandomSource(turn), log, "level ");
         var level = fakeLevel(fake);
         var pos = new net.minecraft.core.BlockPos(48, 31, 80);
         var entity = type.create(serverLevel(), reason);
         System.out.println("spawn " + turn);
         if (entity == null) {
            System.out.println("nothing");
            continue;
         }
         entity.snapTo(pos, 0.0F, 0.0F);
         if (entity instanceof net.minecraft.world.entity.Mob mob) {
            mob.finalizeSpawn(level, level.getCurrentDifficultyAt(pos), reason, null);
         }
         level.addFreshEntityWithPassengers(entity);
         System.out.print(log);
         var output = net.minecraft.world.level.storage.TagValueOutput.createWithContext(net.minecraft.util.ProblemReporter.DISCARDING, access);
         entity.getRootVehicle().save(output);
         System.out.println("spawned " + hex(output.buildResult()) + " " + output.buildResult());
      }
   }

   static StringBuilder drawLog;

   /**
    * The draws a structure's start makes from its own random in a chunk of a flat world, each as `draw kind value`,
    * then the pieces they led to as `piece` lines of NBT.
    */
   static void draws(final String name, final long seed, final int cx, final int cz, final String terrain) throws Exception {
      boolean normal = terrain.equals("normal");
      Fake fake = new Fake(normal ? "bedrock" : terrain, System.getenv().getOrDefault("PROBE_BIOME", "minecraft:plains"), new StringBuilder());
      fake.quiet = true;
      var source = normal ? generator : flat(fake);
      RandomState randomState = RandomState.createForTesting(access.lookupOrThrow(Registries.NOISE), seed, generator.generatorSettings().value());
      var registry = access.lookupOrThrow(Registries.STRUCTURE);
      Structure structure = registry.getOrThrow(ResourceKey.create(Registries.STRUCTURE, Identifier.parse(name))).value();
      ChunkPos origin = new ChunkPos(cx, cz);
      WorldgenRandom random = new WorldgenRandom(new net.minecraft.world.level.levelgen.LegacyRandomSource(0L)) {
         void note(final String kind, final Object value) {
            if (drawLog != null) drawLog.append("draw ").append(kind).append(' ').append(value).append('\n');
         }
         @Override public int nextInt() { int v = super.nextInt(); note("int", v); return v; }
         @Override public int nextInt(int bound) { int v = super.nextInt(bound); note("int(" + bound + ")", v); return v; }
         @Override public long nextLong() { long v = super.nextLong(); note("long", v); return v; }
         @Override public boolean nextBoolean() { boolean v = super.nextBoolean(); note("bool", v); return v; }
         @Override public float nextFloat() { float v = super.nextFloat(); note("float", v); return v; }
         @Override public double nextDouble() { double v = super.nextDouble(); note("double", v); return v; }
      };
      random.setLargeFeatureSeed(seed, cx, cz);
      drawLog = new StringBuilder();
      var sampler = randomState.createClimateSampler(net.minecraft.world.level.levelgen.densityfunction.SamplerContext.EMPTY_UNCACHED);
      var resolver = source.getBiomeSource().createUncachedResolver(randomState);
      var context = new Structure.GenerationContext(access, source, source.getBiomeSource(), sampler,
         resolver, randomState, templates, random, seed, origin, HEIGHT, biome -> true);
      var stub = structure.findValidGenerationPoint(context);
      System.out.println("run " + name + " " + seed + " " + cx + " " + cz + " | " + terrain);
      if (stub.isEmpty()) {
         System.out.print(drawLog);
         System.out.println("start none");
         return;
      }
      var pieces = stub.get().getPiecesBuilder().build();
      System.out.println("reference " + stub.get().position());
      System.out.print(drawLog);
      var saving = new StructurePieceSerializationContext(access, templates);
      for (var piece : pieces.pieces()) System.out.println("piece " + piece.createTag(saving));
   }

   /**
    * The placement settings of a start's template pieces. Before a chunk each is given a recording random, so the
    * trace shows what its processors draw; that replaces the random vanilla would use, so the blocks differ from a
    * real placement. After a chunk the processors each piece used are printed as their own JSON.
    */
   static void settings(final StructureStart start, final StringBuilder log, final boolean before) throws Exception {
      int number = 0;
      for (var piece : start.getPieces()) {
         for (Class<?> type = piece.getClass(); type != null; type = type.getSuperclass()) {
            for (Field field : type.getDeclaredFields()) {
               if (field.getType() != net.minecraft.world.level.levelgen.structure.templatesystem.StructurePlaceSettings.class) continue;
               field.setAccessible(true);
               var settings = (net.minecraft.world.level.levelgen.structure.templatesystem.StructurePlaceSettings)field.get(piece);
               if (settings == null) continue;
               if (before) {
                  settings.setRandom(new Recording(RandomSource.create(0), log, "settings " + number + " "));
               } else {
                  var list = new net.minecraft.world.level.levelgen.structure.templatesystem.StructureProcessorList(settings.getProcessors());
                  var json = net.minecraft.world.level.levelgen.structure.templatesystem.StructureProcessorType.DIRECT_CODEC
                     .encodeStart(access.createSerializationContext(com.mojang.serialization.JsonOps.INSTANCE), list);
                  log.append("processors ").append(number).append(' ').append(json.result().map(Object::toString).orElse(json.toString())).append('\n');
               }
            }
         }
         number++;
      }
   }

   /** A random source that prints every draw, so a trace shows what an algorithm asks for. */
   static final class Recording implements RandomSource {
      final RandomSource inner;
      final StringBuilder log;
      /** Goes before each line, to tell one source's draws from another's. */
      final String prefix;

      Recording(final RandomSource inner, final StringBuilder log, final String prefix) {
         this.inner = inner;
         this.log = log;
         this.prefix = prefix;
      }

      public RandomSource fork() { log.append(prefix).append("fork\n"); return inner.fork(); }
      public PositionalRandomFactory forkPositional() { log.append(prefix).append("forkPositional\n"); return inner.forkPositional(); }
      public void setSeed(long seed) { log.append(prefix).append("setSeed ").append(seed).append('\n'); inner.setSeed(seed); }
      public int nextInt() { int v = inner.nextInt(); log.append(prefix).append("int ").append(v).append('\n'); return v; }
      public int nextInt(int bound) { int v = inner.nextInt(bound); log.append(prefix).append("int(").append(bound).append(") ").append(v).append('\n'); return v; }
      public long nextLong() { long v = inner.nextLong(); log.append(prefix).append("long ").append(v).append('\n'); return v; }
      public boolean nextBoolean() { boolean v = inner.nextBoolean(); log.append(prefix).append("bool ").append(v).append('\n'); return v; }
      public float nextFloat() { float v = inner.nextFloat(); log.append(prefix).append("float ").append(v).append('\n'); return v; }
      public double nextDouble() { double v = inner.nextDouble(); log.append(prefix).append("double ").append(v).append('\n'); return v; }
      public double nextGaussian() { double v = inner.nextGaussian(); log.append(prefix).append("gaussian ").append(v).append('\n'); return v; }
   }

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
      long seed = 42;
      final List<String> entities = new ArrayList<>();
      /** Every tick asked for, once each, in the order they were first asked for. */
      final java.util.LinkedHashSet<String> ticks = new java.util.LinkedHashSet<>();
      /** What the level hands out as its own random. */
      RandomSource levelRandom = RandomSource.create(0);

      record Box(int x1, int x2, int z1, int z2, List<net.minecraft.world.level.block.state.BlockState> layers) {}

      Fake(final String terrain, final String biome, final StringBuilder log) throws Exception {
         String[] columns = terrain.split("/");
         layers = parseLayers(columns[0]);
         for (int i = 1; i < columns.length; i++) {
            String[] box = columns[i].split(":", 2);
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
         for (String layer : text.trim().split(",(?![^\\[\\]]*\\])")) {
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
         int i = y - BOTTOM;
         return i >= 0 && i < column.size() ? column.get(i) : net.minecraft.world.level.block.Blocks.AIR.defaultBlockState();
      }

      /** The chunk at `x z`, made from the layers the first time it is asked for. */
      net.minecraft.world.level.chunk.ProtoChunk chunk(final int x, final int z) {
         return chunks.computeIfAbsent(new ChunkPos(x, z), pos -> {
            var chunk = new net.minecraft.world.level.chunk.ProtoChunk(pos, net.minecraft.world.level.chunk.UpgradeData.EMPTY, HEIGHT, factory(biome), null);
            chunk.fillNoiseBiomesFromNoise(factory, (qx, qy, qz) -> biomeAt(qx >> 2, qz >> 2));
            chunk.fillBiomes((bx, by, bz) -> biomeAt(bx >> 4, bz >> 4));
            for (int y = BOTTOM; y < TOP; y++) {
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

      /** A column's height. The worldgen heightmaps stop at the terrain, as a real chunk's do once decoration begins. */
      int height(final net.minecraft.world.level.levelgen.Heightmap.Types type, final int x, final int z) {
         boolean frozen = type == net.minecraft.world.level.levelgen.Heightmap.Types.WORLD_SURFACE_WG
            || type == net.minecraft.world.level.levelgen.Heightmap.Types.OCEAN_FLOOR_WG;
         for (int y = TOP - 1; y >= BOTTOM; y--) {
            if (type.isOpaque().test(frozen ? layer(x, y, z) : get(new net.minecraft.core.BlockPos(x, y, z)))) return y + 1;
         }
         return BOTTOM;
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
            case "removeBlock": {
               net.minecraft.core.BlockPos pos = ((net.minecraft.core.BlockPos)args[0]).immutable();
               line("remove " + pos.getX() + " " + pos.getY() + " " + pos.getZ());
               set(pos, net.minecraft.world.level.block.Blocks.AIR.defaultBlockState());
               return true;
            }
            case "getHeight": {
               if (args == null || args.length == 0) return TOP - BOTTOM;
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
            case "getMinY": return BOTTOM;
            case "getSeaLevel": return SEA;
            case "getBrightness":
            case "getRawBrightness": return brightness;
            case "getSeed": line("seed"); return seed;
            case "getDifficulty": return difficulty();
            case "enabledFeatures": return net.minecraft.world.flag.FeatureFlags.DEFAULT_FLAGS;
            // A chunk being decorated has no entities to find.
            case "getEntities": line("entities"); return List.of();
            case "getCurrentDifficultyAt": return new net.minecraft.world.DifficultyInstance(difficulty(), 0L, 0L, 0.0F);
            case "addFreshEntity": {
               var entity = (net.minecraft.world.entity.Entity)args[0];
               var output = net.minecraft.world.level.storage.TagValueOutput.createWithContext(net.minecraft.util.ProblemReporter.DISCARDING, access);
               entity.save(output);
               line("entity " + output.buildResult());
               entities.add(hex(output.buildResult()) + " " + output.buildResult());
               return true;
            }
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
            case "scheduleTick": {
               net.minecraft.core.BlockPos pos = (net.minecraft.core.BlockPos)args[0];
               String ticked = args[1] instanceof net.minecraft.world.level.block.Block block
                  ? "block " + BuiltInRegistries.BLOCK.getKey(block)
                  : "fluid " + BuiltInRegistries.FLUID.getKey((net.minecraft.world.level.material.Fluid)args[1]);
               String tick = pos.getX() + " " + pos.getY() + " " + pos.getZ() + " " + ticked;
               line("tick " + tick + " " + args[2]);
               ticks.add(tick);
               return null;
            }
            case "playSound":
            case "addParticle":
            case "gameEvent":
            case "levelEvent": return null;
            case "getRandom": return levelRandom;
            case "toString": return "Fake";
            case "hashCode": return 0;
            case "equals": return proxy == args[0];
            default:
               if (method.isDefault()) return java.lang.reflect.InvocationHandler.invokeDefault(proxy, method, args);
               throw new UnsupportedOperationException(method.toString());
         }
      }
   }

   static net.minecraft.server.level.ServerLevel serverLevel;

   /**
    * A real overworld for what pieces fetch through the level: templates, and a world to make mobs in. It
    * belongs to a server that never ticks or listens, with a world folder under the working directory. Every
    * block read and write still goes through the fake level.
    */
   /** The seed of the server level behind the fake one: the run's own, as some pieces ask that level for it. */
   static long worldSeed;

   static net.minecraft.server.level.ServerLevel serverLevel() throws Exception {
      if (serverLevel == null) serverLevel = server(worldSeed).getLevel(dimension());
      return serverLevel;
   }

   /** The difficulty of the fake level and its server: `PROBE_DIFFICULTY`, or normal. */
   static net.minecraft.world.Difficulty difficulty() {
      String name = System.getenv("PROBE_DIFFICULTY");
      return name == null ? net.minecraft.world.Difficulty.NORMAL : net.minecraft.world.Difficulty.valueOf(name.toUpperCase());
   }

   /** A normal world with structures on, at `difficulty()`, that has generated nothing yet. */
   static net.minecraft.gametest.framework.GameTestServer server(final long seed) throws Exception {
      var folder = java.nio.file.Files.createTempDirectory(java.nio.file.Path.of("."), "world-");
      Runtime.getRuntime().addShutdownHook(new Thread(() -> {
         try (var files = java.nio.file.Files.walk(folder)) {
            files.sorted(Comparator.reverseOrder()).forEach(file -> file.toFile().delete());
         } catch (java.io.IOException e) {
            // Left for the next clean of the working directory.
         }
      }));
      var storage = net.minecraft.world.level.storage.LevelStorageSource.createDefault(folder).createAccess("world");
      var packs = net.minecraft.server.packs.repository.ServerPacksSource.createPackRepository(storage);
      var packConfig = new net.minecraft.server.WorldLoader.PackConfig(packs, net.minecraft.world.level.WorldDataConfiguration.DEFAULT, false, true);
      var config = new net.minecraft.server.WorldLoader.InitConfig(packConfig, net.minecraft.commands.Commands.CommandSelection.DEDICATED,
         net.minecraft.server.permissions.PermissionSet.ALL_PERMISSIONS);
      var stem = net.minecraft.util.Util.blockUntilDone(executor -> net.minecraft.server.WorldLoader.load(config, context -> {
         var dimensions = net.minecraft.world.level.levelgen.presets.WorldPresets.createNormalWorldDimensions(context.datapackWorldRegistries());
         var baked = dimensions.bake(context.datapackDimensions().lookupOrThrow(Registries.LEVEL_STEM));
         var difficulty = new net.minecraft.world.level.LevelSettings.DifficultySettings(difficulty(), false, false);
         var settings = new net.minecraft.world.level.LevelSettings("Structure Probe", net.minecraft.world.level.GameType.SURVIVAL, difficulty, false, context.dataConfiguration());
         var data = new net.minecraft.world.level.storage.PrimaryLevelData(settings, baked.specialWorldProperty(), com.mojang.serialization.Lifecycle.stable());
         // No spawn preparation: nothing generates until a command asks for it.
         data.setInitialized(true);
         var generation = new net.minecraft.world.level.levelgen.WorldGenSettings(new WorldOptions(seed, true, false), dimensions);
         return new net.minecraft.server.WorldLoader.DataLoadOutput<>(
            new net.minecraft.world.level.storage.LevelDataAndDimensions.WorldDataAndGenSettings(data, generation), baked.dimensionsRegistryAccess());
      }, net.minecraft.server.WorldStem::new, net.minecraft.util.Util.backgroundExecutor(), executor)).get();
      var constructor = net.minecraft.gametest.framework.GameTestServer.class.getDeclaredConstructor(Thread.class,
         net.minecraft.world.level.storage.LevelStorageSource.LevelStorageAccess.class, net.minecraft.server.packs.repository.PackRepository.class,
         net.minecraft.server.WorldStem.class, java.util.Optional.class, boolean.class, int.class);
      constructor.setAccessible(true);
      var server = constructor.newInstance(Thread.currentThread(), storage, packs, stem, java.util.Optional.empty(), false, 1);
      server.setPlayerList(new net.minecraft.server.players.PlayerList(server, server.registries(),
         new net.minecraft.world.level.storage.PlayerDataStorage(storage, net.minecraft.util.datafix.DataFixers.getDataFixer()), server.notificationManager()) {});
      var initialise = net.minecraft.server.MinecraftServer.class.getDeclaredMethod("createLevels");
      initialise.setAccessible(true);
      initialise.invoke(server);
      return server;
   }

   static void bindField(final Class<?> owner, final Object target, final Object value) throws Exception {
      var field = java.util.Arrays.stream(owner.getDeclaredFields())
         .filter(f -> f.getType().isInstance(value)).findFirst().orElseThrow();
      field.setAccessible(true);
      field.set(target, value);
   }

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

   static net.minecraft.world.level.WorldGenLevel fakeLevel(final Fake fake) {
      return (net.minecraft.world.level.WorldGenLevel)java.lang.reflect.Proxy.newProxyInstance(
         StructureProbe.class.getClassLoader(), new Class<?>[]{net.minecraft.world.level.WorldGenLevel.class}, fake);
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
         if (System.getenv().containsKey("PROBE_MARKS")) {
            var lists = c.getPostProcessing();
            for (int i = 0; i < lists.length; i++) if (lists[i] != null) {
               for (short offset : lists[i]) {
                  var at = net.minecraft.world.level.chunk.ProtoChunk.unpackOffsetCoordinates(offset, c.getSectionYFromSectionIndex(i), pos);
                  log.append("mark ").append(at.toShortString()).append(' ').append(describe(c.getBlockState(at))).append('\n');
               }
            }
         }
         for (int y = BOTTOM; y < TOP; y++) for (int i = 0; i < 256; i++) {
            var at = new net.minecraft.core.BlockPos(pos.getMinBlockX() + (i & 15), y, pos.getMinBlockZ() + (i >> 4));
            var state = c.getBlockState(at);
            if (state != fake.layer(at.getX(), y, at.getZ())) log.append("final ").append(at.getX()).append(' ').append(y).append(' ').append(at.getZ()).append(' ').append(describe(state)).append('\n');
         }
      });
   }}
