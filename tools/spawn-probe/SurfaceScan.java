import com.mojang.serialization.Lifecycle;
import java.nio.file.Files;
import java.nio.file.Path;
import java.time.Duration;
import java.util.Comparator;
import java.util.List;
import java.util.Optional;
import jdk.jfr.Recording;
import jdk.jfr.consumer.RecordingFile;
import net.minecraft.SharedConstants;
import net.minecraft.commands.Commands;
import net.minecraft.core.registries.Registries;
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
import net.minecraft.world.level.GameType;
import net.minecraft.world.level.LevelSettings;
import net.minecraft.world.level.WorldDataConfiguration;
import net.minecraft.world.level.block.Blocks;
import net.minecraft.world.level.chunk.status.ChunkStatus;
import net.minecraft.world.level.levelgen.FlatLevelSource;
import net.minecraft.world.level.levelgen.WorldGenSettings;
import net.minecraft.world.level.levelgen.WorldOptions;
import net.minecraft.world.level.levelgen.flat.FlatLayerInfo;
import net.minecraft.world.level.levelgen.presets.WorldPresets;
import net.minecraft.world.level.storage.LevelDataAndDimensions;
import net.minecraft.world.level.storage.LevelStorageSource;
import net.minecraft.world.level.storage.PrimaryLevelData;

/** Records which chunks vanilla finishes while looking for dry ground. */
public final class SurfaceScan {
   public static void main(String[] args) {
      try {
         run();
      } catch (Exception error) {
         error.printStackTrace();
         System.exit(1);
      }
      System.exit(0);
   }

   private static void run() throws Exception {
      SharedConstants.tryDetectVersion();
      Bootstrap.bootStrap();
      var settings = new DedicatedServerSettings(Path.of("server.properties"));
      Path trace = Path.of("spawn.jfr");
      try (var storage = LevelStorageSource.createDefault(Path.of(".")).validateAndCreateAccess("world");
           var recording = new Recording()) {
         recording.enable(ChunkGenerationEvent.class).withThreshold(Duration.ZERO);
         recording.start();
         var packs = ServerPacksSource.createPackRepository(storage);
         var stem = loadWorld(packs, settings);
         var server = new OfflineServer(storage, packs, stem, settings);
         try {
            server.open(storage, stem);
         } finally {
            recording.stop();
            recording.dump(trace);
            server.close();
         }
      }

      var chunks = RecordingFile.readAllEvents(trace).stream()
         .filter(event -> event.getEventType().getName().equals(ChunkGenerationEvent.EVENT_NAME))
         .filter(event -> event.getString("status").equals(ChunkStatus.FULL.getName()))
         .sorted(Comparator.comparing(event -> event.getStartTime()))
         .map(event -> event.getInt("chunkPosX") + " " + event.getInt("chunkPosZ"))
         .toList();
      Files.write(Path.of("spawn-chunks.txt"), chunks);
      Files.delete(trace);
   }

   private static WorldStem loadWorld(PackRepository packs, DedicatedServerSettings settings) {
      var config = new WorldLoader.InitConfig(
         new WorldLoader.PackConfig(packs, WorldDataConfiguration.DEFAULT, false, true),
         Commands.CommandSelection.DEDICATED, settings.getProperties().functionPermissions);
      return WorldLoader.load(config, context -> {
         var registries = context.datapackWorldRegistries();
         var dimensions = registries.lookupOrThrow(Registries.WORLD_PRESET)
            .getOrThrow(WorldPresets.FLAT).value().createWorldDimensions();
         var flat = ((FlatLevelSource) dimensions.overworld()).settings();
         // An unbroken sea makes the search try every chunk it can reach.
         var layers = List.of(new FlatLayerInfo(1, Blocks.BEDROCK), new FlatLayerInfo(8, Blocks.WATER));
         var generator = new FlatLevelSource(flat.withBiomeAndLayers(layers, Optional.empty(), flat.getBiome()));
         dimensions = dimensions.replaceOverworldGenerator(registries, generator);
         var baked = dimensions.bake(context.datapackDimensions().lookupOrThrow(Registries.LEVEL_STEM));
         var worldSettings = new LevelSettings("Spawn scan", GameType.SURVIVAL,
            new LevelSettings.DifficultySettings(Difficulty.PEACEFUL, false, false),
            true, context.dataConfiguration());
         var data = new PrimaryLevelData(worldSettings, baked.specialWorldProperty(), Lifecycle.stable());
         var generation = new WorldGenSettings(new WorldOptions(42, false, false), dimensions);
         return new WorldLoader.DataLoadOutput<>(
            new LevelDataAndDimensions.WorldDataAndGenSettings(data, generation),
            baked.dimensionsRegistryAccess());
      }, WorldStem::new, Runnable::run, Runnable::run).join();
   }

   private static final class OfflineServer extends DedicatedServer {
      OfflineServer(LevelStorageSource.LevelStorageAccess storage, PackRepository packs,
                    WorldStem stem, DedicatedServerSettings settings) {
         super(Thread.currentThread(), storage, packs, stem, Optional.empty(), settings,
            DataFixers.getDataFixer(), new Services(null, null, null, null, null),
            null, new NotificationManager());
      }

      void open(LevelStorageSource.LevelStorageAccess storage, WorldStem stem) {
         setPlayerList(new DedicatedPlayerList(this, stem.registries(), storage.createPlayerStorage()));
         createLevels();
      }
   }
}
