import java.util.ArrayList;
import java.util.HashMap;
import java.util.List;
import java.util.Map;
import net.minecraft.core.Holder;
import net.minecraft.core.HolderLookup;
import net.minecraft.core.registries.Registries;
import net.minecraft.resources.Identifier;
import net.minecraft.resources.ResourceKey;
import net.minecraft.world.level.ChunkPos;
import net.minecraft.world.level.LevelHeightAccessor;

/**
 * Terrain for placement probes. Layers run from the bottom up as block*count,block*count,...
 * with air above. Each / x1..x2 z1..z2 : layers overrides the columns in that box, last wins.
 */
abstract class ProbeTerrain implements java.lang.reflect.InvocationHandler {
   final Map<ChunkPos, net.minecraft.world.level.chunk.ProtoChunk> chunks = new HashMap<>();
   final Map<net.minecraft.core.BlockPos, net.minecraft.world.level.block.entity.BlockEntity> blockEntities = new HashMap<>();
   final List<net.minecraft.world.level.block.state.BlockState> layers;
   final List<Box> boxes = new ArrayList<>();
   final Holder<net.minecraft.world.level.biome.Biome> biome;
   final StringBuilder log;
   final int brightness = Integer.parseInt(System.getenv().getOrDefault("PROBE_BRIGHTNESS", "0"));
   boolean quiet;

   record Box(int x1, int x2, int z1, int z2, List<net.minecraft.world.level.block.state.BlockState> layers) {}

   private final HolderLookup.Provider lookup;
   private final LevelHeightAccessor bounds;

   ProbeTerrain(HolderLookup.Provider lookup, LevelHeightAccessor bounds, String terrain, String biome,
                StringBuilder log, String separator, int boxLimit) throws Exception {
      this.lookup = lookup;
      this.bounds = bounds;
      String[] columns = terrain.split("/");
      layers = parseLayers(columns[0], separator);
      for (int i = 1; i < columns.length; i++) {
         String[] box = columns[i].split(":", boxLimit);
         String[] spans = box[0].trim().split(" ");
         String[] x = spans[0].split("\\.\\.");
         String[] z = spans[1].split("\\.\\.");
         boxes.add(new Box(Integer.parseInt(x[0]), Integer.parseInt(x[1]), Integer.parseInt(z[0]), Integer.parseInt(z[1]), parseLayers(box[1], separator)));
      }
      this.biome = lookup.lookupOrThrow(Registries.BIOME).getOrThrow(ResourceKey.create(Registries.BIOME, Identifier.parse(biome)));
      this.log = log;
   }

   private List<net.minecraft.world.level.block.state.BlockState> parseLayers(String text, String separator) throws Exception {
      List<net.minecraft.world.level.block.state.BlockState> layers = new ArrayList<>();
      for (String layer : text.trim().split(separator)) {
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
      int i = y - bounds.getMinY();
      return i >= 0 && i < column.size() ? column.get(i) : net.minecraft.world.level.block.Blocks.AIR.defaultBlockState();
   }

   /** The chunk at `x z`, made from the layers the first time it is asked for. */
   net.minecraft.world.level.chunk.ProtoChunk chunk(final int x, final int z) {
      return chunks.computeIfAbsent(new ChunkPos(x, z), pos -> {
         var chunk = new net.minecraft.world.level.chunk.ProtoChunk(pos, net.minecraft.world.level.chunk.UpgradeData.EMPTY, bounds, factory(biome), null);
         chunk.fillNoiseBiomesFromNoise(factory, (qx, qy, qz) -> biomeAt(qx >> 2, qz >> 2));
         chunk.fillBiomes((bx, by, bz) -> biomeAt(bx >> 4, bz >> 4));
         for (int y = bounds.getMinY(); y <= bounds.getMaxY(); y++) {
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

   void line(final String text) {
      if (!quiet) log.append(text).append('\n');
   }

   Holder<net.minecraft.world.level.biome.Biome> biomeAt(int chunkX, int chunkZ) {
      return biome;
   }

   static String describe(final net.minecraft.world.level.block.state.BlockState state) {
      String name = net.minecraft.core.registries.BuiltInRegistries.BLOCK.getKey(state.getBlock()).toString();
      if (state.getProperties().isEmpty()) return name;
      StringBuilder sb = new StringBuilder(name).append('[');
      state.getValues().forEach(p -> sb.append(p.property().getName()).append('=').append(p.valueName()).append(','));
      sb.setCharAt(sb.length() - 1, ']');
      return sb.toString();
   }

   net.minecraft.world.level.block.state.BlockState parseState(final String text) throws Exception {
      return net.minecraft.commands.arguments.blocks.BlockStateParser.parseForBlock(
         lookup.lookupOrThrow(Registries.BLOCK), text, false).blockState();
   }

   static net.minecraft.world.level.chunk.PalettedContainerFactory factory;

   net.minecraft.world.level.chunk.PalettedContainerFactory factory(final Holder<net.minecraft.world.level.biome.Biome> fallback) {
      if (factory == null) {
         net.minecraft.core.IdMapper<Holder<net.minecraft.world.level.biome.Biome>> biomes = new net.minecraft.core.IdMapper<>();
         lookup.lookupOrThrow(Registries.BIOME).listElements().forEach(biomes::add);
         factory = new net.minecraft.world.level.chunk.PalettedContainerFactory(
            net.minecraft.world.level.chunk.Strategy.createForBlockStates(net.minecraft.world.level.block.Block.BLOCK_STATE_REGISTRY),
            net.minecraft.world.level.block.Blocks.AIR.defaultBlockState(), null,
            fallback, net.minecraft.world.level.chunk.Strategy.createForNoiseBiomes(biomes), null,
            net.minecraft.world.level.chunk.Strategy.createForBiomes(biomes), null);
      }
      return factory;
   }
}
