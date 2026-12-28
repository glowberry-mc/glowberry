import com.mojang.serialization.Lifecycle;
import java.io.IOException;
import java.nio.file.Files;
import java.nio.file.Path;
import java.time.Duration;
import java.util.ArrayList;
import java.util.Optional;
import java.util.concurrent.CompletableFuture;
import java.util.concurrent.locks.LockSupport;
import jdk.jfr.Recording;
import jdk.jfr.consumer.RecordingFile;
import net.minecraft.SharedConstants;
import net.minecraft.commands.Commands;
import net.minecraft.core.BlockPos;
import net.minecraft.core.Direction;
import net.minecraft.core.registries.Registries;
import net.minecraft.world.level.block.Block;
import net.minecraft.world.level.block.Blocks;
import net.minecraft.world.level.chunk.ProtoChunk;
import net.minecraft.resources.Identifier;
import net.minecraft.resources.ResourceKey;
import net.minecraft.server.Bootstrap;
import net.minecraft.server.Services;
import net.minecraft.server.WorldLoader;
import net.minecraft.server.WorldStem;
import net.minecraft.server.dedicated.DedicatedPlayerList;
import net.minecraft.server.dedicated.DedicatedServer;
import net.minecraft.server.dedicated.DedicatedServerSettings;
import net.minecraft.server.notifications.NotificationManager;
import net.minecraft.server.packs.repository.PackRepository;
import net.minecraft.server.packs.repository.ServerPacksSource;
import net.minecraft.util.datafix.DataFixers;
import net.minecraft.util.profiling.jfr.event.ChunkGenerationEvent;
import net.minecraft.world.Difficulty;
import net.minecraft.world.level.ChunkPos;
import net.minecraft.world.level.GameType;
import net.minecraft.world.level.LevelSettings;
import net.minecraft.world.level.WorldDataConfiguration;
import net.minecraft.world.level.chunk.LevelChunk;
import net.minecraft.world.level.chunk.status.ChunkStatus;
import net.minecraft.world.level.levelgen.WorldDimensions;
import net.minecraft.world.level.levelgen.WorldGenSettings;
import net.minecraft.world.level.storage.LevelDataAndDimensions;
import net.minecraft.world.level.storage.LevelStorageSource;
import net.minecraft.world.level.storage.PrimaryLevelData;

/** Requests individual vanilla chunk statuses and verifies the actual decoration order. */
public final class WorldDiffProbe {
   public static void main(String[] args) {
      try {
         run(Integer.parseInt(args[0]), Integer.parseInt(args[1]),
            Integer.parseInt(args[2]), Integer.parseInt(args[3]),
            args.length > 4 ? args[4] : "overworld");
      } catch (Exception error) {
         error.printStackTrace();
         System.exit(1);
      }
      // The dedicated server owns background executors even without a tick loop.
      System.exit(0);
   }

   // Capture the six actual neighbours before the shape pass, including
   // walls across chunk edges. A growth can have more than one mark.
   private static void recordGrowth(net.minecraft.server.level.ServerLevel level, LevelChunk chunk,
                                   ArrayList<String> rows) {
      var before = new java.util.LinkedHashMap<BlockPos, String>();
      var marks = chunk.getPostProcessing();
      for (int i = 0; i < marks.length; i++) {
         if (marks[i] == null) continue;
         for (short offset : marks[i]) {
            var pos = ProtoChunk.unpackOffsetCoordinates(offset, chunk.getSectionYFromSectionIndex(i), chunk.getPos());
            int x = pos.getX() & 15, z = pos.getZ() & 15;
            if (x != 0 && x != 15 && z != 0 && z != 15) continue;
            var state = chunk.getBlockState(pos);
            if (!state.is(Blocks.GLOW_LICHEN) && !state.is(Blocks.SCULK_VEIN)) continue;
            String row = pos.getX() + " " + pos.getY() + " " + pos.getZ() + " " + Block.getId(state);
            for (var side : Direction.values()) row += " " + Block.getId(level.getBlockState(pos.relative(side)));
            before.put(pos, row);
         }
      }
      chunk.postProcessGeneration(level);
      before.forEach((pos, row) -> rows.add(row + " " + Block.getId(chunk.getBlockState(pos))));
   }

   // The old sweep seed no longer grows a vine here. Give a marked lava
   // source just one way out, through the tip of a hanging vine.
   private static void caveVines(net.minecraft.server.level.ServerLevel level, LevelChunk chunk) throws IOException {
      var rows = new ArrayList<String>();
      for (int z : new int[]{4, 10}) {
         var source = new BlockPos(6, 200, z);
         for (var wall : new BlockPos[]{source.below(), source.west(), source.north(), source.south(), source.east().above(2)}) {
            level.setBlock(wall, Blocks.STONE.defaultBlockState(), 18);
         }
         var body = Blocks.CAVE_VINES_PLANT.defaultBlockState()
            .setValue(net.minecraft.world.level.block.state.properties.BlockStateProperties.BERRIES, z == 10);
         level.setBlock(source.east().above(), body, 18);
         level.setBlock(source.east(), Blocks.CAVE_VINES.defaultBlockState(), 18);
         level.setBlock(source, Blocks.LAVA.defaultBlockState(), 18);
         var marks = chunk.getPostProcessing();
         int section = chunk.getSectionIndex(200);
         if (marks[section] == null) marks[section] = new it.unimi.dsi.fastutil.shorts.ShortArrayList();
         marks[section].add((short)(6 | (200 & 15) << 4 | z << 8));
      }
      chunk.postProcessGeneration(level);
      for (int z : new int[]{4, 10}) {
         var tip = new BlockPos(7, 200, z);
         rows.add(z + " " + Block.getId(chunk.getBlockState(tip)) + " " + Block.getId(chunk.getBlockState(tip.above())));
      }
      Files.write(Path.of("vines.txt"), rows);
   }

   private static void run(int minX, int minZ, int maxX, int maxZ, String dimension) throws Exception {
      SharedConstants.tryDetectVersion();
      Bootstrap.bootStrap();
      var settings = new DedicatedServerSettings(Path.of("server.properties"));
      var requested = new ArrayList<ChunkPos>();
      Path trace = Path.of("generation.jfr");
      try (var storage = LevelStorageSource.createDefault(Path.of(".")).validateAndCreateAccess("world");
           var recording = new Recording()) {
         recording.enable(ChunkGenerationEvent.class).withThreshold(Duration.ZERO);
         recording.start();
         var packs = ServerPacksSource.createPackRepository(storage);
         var server = new OfflineServer(storage, packs, loadWorld(packs, settings), settings);
         try {
            server.open(storage);
            var level = server.getLevel(ResourceKey.create(Registries.DIMENSION,
               Identifier.parse(dimension)));
            var chunks = level.getChunkSource();
            if (System.getenv("PROBE_PACK_BIOMES") != null) {
               var source = chunks.getGenerator().getBiomeSource();
               var rows = new ArrayList<String>();
               if (source instanceof net.minecraft.world.level.biome.MultiNoiseBiomeSource) {
                  var method = source.getClass().getDeclaredMethod("parameters");
                  method.setAccessible(true);
                  var list = (net.minecraft.world.level.biome.Climate.ParameterList<?>) method.invoke(source);
                  for (int depth : new int[]{-2500, 5000, 2500, 0, -2500}) {
                     var point = new net.minecraft.world.level.biome.Climate.TargetPoint(0, 0, 0, 0, depth, 0);
                     rows.add(depth + " " + list.findValue(point));
                  }
               } else {
                  var resolver = source.createUncachedResolver(chunks.randomState());
                  for (int x : new int[]{-262145, -262144, -5, -4, -1, 0, 4, 262144})
                     rows.add(x + " " + resolver.getNoiseBiome(x, 0, 0).unwrapKey().orElseThrow().identifier());
               }
               Files.write(Path.of("pack-biomes.txt"), rows);
            }
            if (System.getenv("PROBE_ORDER") != null) {
               for (var key : java.util.List.of(Registries.STRUCTURE, Registries.STRUCTURE_SET, Registries.PLACED_FEATURE, Registries.CARVER)) {
                  var names = level.registryAccess().lookupOrThrow(key).listElements()
                     .map(h -> h.key().identifier().toString()).toList();
                  Files.write(Path.of(key.identifier().getPath().replace("/", "_") + ".txt"), names);
               }
            }
            for (int z = minZ - 1; z <= maxZ + 1; z++) {
               for (int x = minX - 1; x <= maxX + 1; x++) {
                  chunks.getChunk(x, z, ChunkStatus.FEATURES, true);
                  requested.add(new ChunkPos(x, z));
               }
            }
            System.out.println("Finished " + requested.size() + " ordered decoration steps");
            for (int z = minZ; z <= maxZ; z++) {
               for (int x = minX; x <= maxX; x++) {
                  chunks.getChunk(x, z, ChunkStatus.FULL, true);
               }
            }
            if (System.getenv("PROBE_SHORT") != null) ShortLevels.record(level);
            var growth = System.getenv("PROBE_EDGE_GROWTH") == null ? null : new ArrayList<String>();
            // Leave one full ring for shape updates that read across chunk borders.
            for (int z = minZ + 1; z < maxZ; z++) {
               for (int x = minX + 1; x < maxX; x++) {
                  var chunk = (LevelChunk) chunks.getChunk(x, z, ChunkStatus.FULL, true);
                  if (x == 0 && z == 0 && System.getenv("PROBE_CAVE_VINES") != null) {
                     caveVines(level, chunk);
                  } else if (growth == null) {
                     chunk.postProcessGeneration(level);
                  } else {
                     recordGrowth(level, chunk, growth);
                  }
               }
            }
            if (growth != null) Files.write(Path.of("growth.txt"), growth);
            // A post-processed fluid can cover a sky opening or extinguish lava.
            var light = chunks.getLightEngine();
            var settled = CompletableFuture.allOf(requested.stream()
               .map(pos -> light.waitForPendingTasks(pos.x(), pos.z()))
               .toArray(CompletableFuture<?>[]::new));
            while (!settled.isDone()) {
               light.tryScheduleUpdate();
               chunks.pollTask();
               LockSupport.parkNanos(1_000_000L);
            }
            settled.join();
         } finally {
            server.close();
         }
         recording.stop();
         recording.dump(trace);
      }

      if (System.getenv("PROBE_REOPEN") != null) return;
      var events = RecordingFile.readAllEvents(trace).stream()
         .filter(event -> event.getEventType().getName().equals(ChunkGenerationEvent.EVENT_NAME))
         .toList();
      var firstLight = events.stream()
         .filter(event -> event.getString("status").equals(ChunkStatus.INITIALIZE_LIGHT.getName()))
         .map(event -> event.getStartTime()).min(java.time.Instant::compareTo).orElseThrow();
      var actual = new ArrayList<ChunkPos>();
      for (var event : events.stream()
            .filter(event -> event.getString("status").equals(ChunkStatus.FEATURES.getName()))
            .sorted(java.util.Comparator.comparing(event -> event.getStartTime())).toList()) {
         var pos = new ChunkPos(event.getInt("chunkPosX"), event.getInt("chunkPosZ"));
         boolean canWriteIntoSample = pos.x() >= minX - 1 && pos.x() <= maxX + 1
            && pos.z() >= minZ - 1 && pos.z() <= maxZ + 1;
         if (canWriteIntoSample || event.getStartTime().isBefore(firstLight)) {
            if (event.getEndTime().isAfter(firstLight)) {
               throw new IllegalStateException("Lighting started before decoration finished; see " + trace);
            }
            actual.add(pos);
         }
      }
      if (!requested.equals(actual)) {
         throw new IllegalStateException("Expected " + requested.size() + " decoration steps, observed "
            + actual.size() + "; see " + trace);
      }
      Files.write(Path.of("decoration-order.txt"), actual.stream().map(pos -> pos.x() + " " + pos.z()).toList());
      Files.delete(trace);
   }

   private static WorldStem loadWorld(PackRepository packs, DedicatedServerSettings settings) {
      var config = new WorldLoader.InitConfig(
         new WorldLoader.PackConfig(packs, WorldDataConfiguration.DEFAULT, false, true),
         Commands.CommandSelection.DEDICATED, settings.getProperties().functionPermissions);
      return WorldLoader.load(config, context -> {
         var dimensions = settings.getProperties().createDimensions(context.datapackWorldRegistries())
            .bake(context.datapackDimensions().lookupOrThrow(Registries.LEVEL_STEM));
         var options = settings.getProperties().worldOptions;
         var difficulty = options.generateStructures() ? Difficulty.EASY : Difficulty.PEACEFUL;
         var worldSettings = new LevelSettings("Worlddiff", GameType.SURVIVAL,
            new LevelSettings.DifficultySettings(difficulty, false, false),
            true, context.dataConfiguration());
         var data = new PrimaryLevelData(worldSettings, dimensions.specialWorldProperty(), Lifecycle.stable());
         // Skip spawn selection, which otherwise requests chunks before the sample.
         data.setInitialized(true);
         var generation = new WorldGenSettings(options, new WorldDimensions(dimensions.dimensions()));
         return new WorldLoader.DataLoadOutput<>(
            new LevelDataAndDimensions.WorldDataAndGenSettings(data, generation),
            dimensions.dimensionsRegistryAccess());
      }, WorldStem::new, Runnable::run, Runnable::run).join();
   }

   private static final class OfflineServer extends DedicatedServer {
      private final WorldStem stem;

      OfflineServer(LevelStorageSource.LevelStorageAccess storage, PackRepository packs,
                    WorldStem stem, DedicatedServerSettings settings) {
         super(Thread.currentThread(), storage, packs, stem, Optional.empty(), settings,
            DataFixers.getDataFixer(), new Services(null, null, null, null, null),
            null, new NotificationManager());
         this.stem = stem;
      }

      void open(LevelStorageSource.LevelStorageAccess storage) {
         setPlayerList(new DedicatedPlayerList(this, stem.registries(), storage.createPlayerStorage()));
         createLevels();
      }
   }
}
