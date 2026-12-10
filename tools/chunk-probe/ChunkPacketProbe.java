import com.mojang.serialization.Lifecycle;
import io.netty.buffer.Unpooled;
import java.nio.file.Files;
import java.nio.file.Path;
import java.util.ArrayList;
import java.util.Optional;
import java.util.concurrent.CompletableFuture;
import java.util.concurrent.locks.LockSupport;
import net.minecraft.SharedConstants;
import net.minecraft.commands.Commands;
import net.minecraft.core.registries.Registries;
import net.minecraft.network.RegistryFriendlyByteBuf;
import net.minecraft.network.protocol.game.ClientboundLevelChunkWithLightPacket;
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
import net.minecraft.world.Difficulty;
import net.minecraft.world.level.ChunkPos;
import net.minecraft.world.level.GameType;
import net.minecraft.world.level.Level;
import net.minecraft.world.level.LevelSettings;
import net.minecraft.world.level.WorldDataConfiguration;
import net.minecraft.world.level.chunk.LevelChunk;
import net.minecraft.world.level.chunk.status.ChunkStatus;
import net.minecraft.world.level.levelgen.WorldDimensions;
import net.minecraft.world.level.levelgen.WorldGenSettings;
import net.minecraft.world.level.levelgen.presets.WorldPresets;
import net.minecraft.world.level.storage.LevelDataAndDimensions;
import net.minecraft.world.level.storage.LevelStorageSource;
import net.minecraft.world.level.storage.PrimaryLevelData;

/**
 * Records the body of each level_chunk_with_light packet a vanilla server
 * would send for an area of the overworld, into {@code <label>/<x>.<z>.bin}.
 * Chunks already in {@code world/} are read from disk; the rest are
 * generated. The world is saved on the way out.
 */
public final class ChunkPacketProbe {
   public static void main(String[] args) {
      try {
         run(args[0], Integer.parseInt(args[1]), Integer.parseInt(args[2]),
            Integer.parseInt(args[3]), Integer.parseInt(args[4]));
      } catch (Exception error) {
         error.printStackTrace();
         System.exit(1);
      }
      System.exit(0);
   }

   private static void run(String label, int minX, int minZ, int maxX, int maxZ) throws Exception {
      SharedConstants.tryDetectVersion();
      Bootstrap.bootStrap();
      var settings = new DedicatedServerSettings(Path.of("server.properties"));
      Path out = Path.of(label);
      Files.createDirectories(out);
      try (var storage = LevelStorageSource.createDefault(Path.of(".")).validateAndCreateAccess("world")) {
         var packs = ServerPacksSource.createPackRepository(storage);
         var server = new OfflineServer(storage, packs, loadWorld(packs, settings), settings);
         try {
            server.open(storage);
            var level = server.getLevel(Level.OVERWORLD);
            var chunks = level.getChunkSource();
            var wanted = new ArrayList<ChunkPos>();
            // A ring beyond the area, so the area's chunks are finished and lit.
            for (int z = minZ - 1; z <= maxZ + 1; z++) {
               for (int x = minX - 1; x <= maxX + 1; x++) {
                  chunks.getChunk(x, z, ChunkStatus.FULL, true);
               }
            }
            for (int z = minZ; z <= maxZ; z++) {
               for (int x = minX; x <= maxX; x++) {
                  wanted.add(new ChunkPos(x, z));
               }
            }
            var light = chunks.getLightEngine();
            var settled = CompletableFuture.allOf(wanted.stream()
               .map(pos -> light.waitForPendingTasks(pos.x(), pos.z()))
               .toArray(CompletableFuture<?>[]::new));
            while (!settled.isDone()) {
               light.tryScheduleUpdate();
               chunks.pollTask();
               LockSupport.parkNanos(1_000_000L);
            }
            settled.join();
            for (var pos : wanted) {
               var chunk = (LevelChunk) chunks.getChunk(pos.x(), pos.z(), ChunkStatus.FULL, true);
               var packet = new ClientboundLevelChunkWithLightPacket(chunk, light, null, null);
               var buffer = new RegistryFriendlyByteBuf(Unpooled.buffer(), server.registryAccess());
               ClientboundLevelChunkWithLightPacket.STREAM_CODEC.encode(buffer, packet);
               byte[] body = new byte[buffer.readableBytes()];
               buffer.readBytes(body);
               Files.write(out.resolve(pos.x() + "." + pos.z() + ".bin"), body);
            }
            System.out.println("Recorded " + wanted.size() + " chunk packets in " + out);
         } finally {
            server.close();
         }
      }
   }

   private static WorldStem loadWorld(PackRepository packs, DedicatedServerSettings settings) {
      var config = new WorldLoader.InitConfig(
         new WorldLoader.PackConfig(packs, WorldDataConfiguration.DEFAULT, false, true),
         Commands.CommandSelection.DEDICATED, settings.getProperties().functionPermissions);
      return WorldLoader.load(config, context -> {
         var dimensions = WorldPresets.createNormalWorldDimensions(context.datapackWorldRegistries())
            .bake(context.datapackDimensions().lookupOrThrow(Registries.LEVEL_STEM));
         var options = settings.getProperties().worldOptions;
         var worldSettings = new LevelSettings("Chunk packets", GameType.SURVIVAL,
            new LevelSettings.DifficultySettings(Difficulty.PEACEFUL, false, false),
            true, context.dataConfiguration());
         var data = new PrimaryLevelData(worldSettings, dimensions.specialWorldProperty(), Lifecycle.stable());
         // Skip spawn selection, which otherwise requests chunks before the area.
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
