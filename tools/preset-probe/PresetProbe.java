import com.google.gson.JsonElement;
import com.google.gson.JsonObject;
import com.google.gson.JsonParser;
import com.mojang.serialization.JsonOps;
import com.mojang.serialization.Lifecycle;
import java.io.IOException;
import java.io.PrintWriter;
import java.io.Writer;
import java.nio.file.Files;
import java.nio.file.Path;
import java.util.Arrays;
import java.util.Comparator;
import java.util.LinkedHashMap;
import java.util.Map;
import java.util.Optional;
import java.util.Properties;
import java.util.Set;
import net.minecraft.SharedConstants;
import net.minecraft.commands.Commands;
import net.minecraft.core.HolderLookup;
import net.minecraft.core.registries.Registries;
import net.minecraft.nbt.CompoundTag;
import net.minecraft.nbt.NbtIo;
import net.minecraft.nbt.NbtOps;
import net.minecraft.resources.RegistryOps;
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
import net.minecraft.world.level.GameType;
import net.minecraft.world.level.LevelHeightAccessor;
import net.minecraft.world.level.LevelSettings;
import net.minecraft.world.level.WorldDataConfiguration;
import net.minecraft.world.level.block.Block;
import net.minecraft.world.level.levelgen.Heightmap;
import net.minecraft.world.level.levelgen.NoiseBasedChunkGenerator;
import net.minecraft.world.level.levelgen.NoiseColumn;
import net.minecraft.world.level.levelgen.RandomState;
import net.minecraft.world.level.levelgen.WorldDimensions;
import net.minecraft.world.level.levelgen.placement.PlacedFeature;
import net.minecraft.world.level.levelgen.WorldGenSettings;
import net.minecraft.world.level.levelgen.structure.placement.ConcentricRingsStructurePlacement;
import net.minecraft.world.level.storage.LevelDataAndDimensions;
import net.minecraft.world.level.storage.LevelStorageSource;
import net.minecraft.world.level.storage.PrimaryLevelData;

/**
 * Records what vanilla's dedicated server saves for each `level-type` and
 * `generator-settings` in cases.json, and where it puts the world spawn for
 * the cases that ask. Every case runs in one JVM.
 */
public final class PresetProbe {
   public static void main(String[] args) {
      try {
         run(Path.of(args[0]), Path.of(args[1]), args[2].equals("spawns"),
            Set.copyOf(Arrays.asList(args).subList(3, args.length)));
      } catch (Exception error) {
         error.printStackTrace();
         System.exit(1);
      }
      System.exit(0);
   }

   private static void run(Path file, Path presets, boolean spawns, Set<String> wanted) throws Exception {
      SharedConstants.tryDetectVersion();
      Bootstrap.bootStrap();
      Map<String, JsonObject> cases = new LinkedHashMap<>();
      for (var entry : JsonParser.parseString(Files.readString(file)).getAsJsonObject().entrySet()) {
         cases.put(entry.getKey(), entry.getValue().getAsJsonObject());
      }
      try (var shipped = Files.list(presets)) {
         for (Path path : shipped.sorted().toList()) {
            var preset = new JsonObject();
            preset.addProperty("type", "minecraft:flat");
            preset.addProperty("spawn", true);
            preset.add("settings", JsonParser.parseString(Files.readString(path)).getAsJsonObject().get("settings"));
            cases.put("preset_" + path.getFileName().toString().replace(".json", ""), preset);
         }
      }
      // Settings alone need the registries, not a server, so those cases share them.
      HolderLookup.Provider registries = null;
      if (!spawns) {
         Path shared = Files.createDirectories(Path.of("shared"));
         Files.writeString(shared.resolve("server.properties"), "");
         try (var storage = LevelStorageSource.createDefault(shared).validateAndCreateAccess("world")) {
            registries = load(ServerPacksSource.createPackRepository(storage),
               new DedicatedServerSettings(shared.resolve("server.properties")), false).registries().compositeAccess();
         }
         delete(shared);
      }
      for (var entry : cases.entrySet()) {
         boolean chosen = wanted.isEmpty() ? !spawns || entry.getValue().has("spawn") : wanted.contains(entry.getKey());
         if (chosen) {
            System.out.println("== " + entry.getKey());
            try {
               record(entry.getKey(), entry.getValue(), registries);
            } catch (Exception error) {
               System.out.println("failed: " + error);
               Files.writeString(Path.of(entry.getKey(), "failed.txt"), error + "\n");
            }
         }
      }
   }

   private static void record(String name, JsonObject given, HolderLookup.Provider registries) throws Exception {
      Path out = Files.createDirectories(Path.of(name));
      JsonElement settings = given.get("settings");
      String text = settings == null ? "{}" : settings.isJsonPrimitive() ? settings.getAsString() : settings.toString();
      var properties = new Properties();
      properties.setProperty("level-type", given.has("type") ? given.get("type").getAsString() : "minecraft:normal");
      properties.setProperty("generator-settings", text);
      properties.setProperty("level-seed", given.has("seed") ? given.get("seed").getAsString() : "42");
      properties.setProperty("generate-structures", given.has("structures") ? given.get("structures").getAsString() : "true");
      Path file = out.resolve(registries == null ? "spawn.properties" : "server.properties");
      try (Writer writer = Files.newBufferedWriter(file)) {
         properties.store(writer, null);
      }
      var read = new DedicatedServerSettings(file);
      boolean bonus = given.has("bonus");
      if (registries != null) {
         var options = read.getProperties().worldOptions.withBonusChest(bonus);
         var saved = new WorldGenSettings(options, read.getProperties().createDimensions(registries));
         var root = new CompoundTag();
         root.put("data", WorldGenSettings.CODEC
            .encodeStart(RegistryOps.create(NbtOps.INSTANCE, registries), saved).getOrThrow());
         NbtIo.writeCompressed(root, out.resolve("world_gen_settings.dat"));
         describe(out.resolve("generators.txt"), saved, registries);
         return;
      }
      String pack = System.getenv("PROBE_PACK");
      if (pack != null) {
         Path from = Path.of(pack);
         Path to = out.resolve("world/datapacks/probe");
         try (var paths = Files.walk(from)) {
            for (Path path : paths.toList()) {
               Path target = to.resolve(from.relativize(path));
               if (Files.isDirectory(path)) {
                  Files.createDirectories(target);
               } else {
                  Files.copy(path, target);
               }
            }
         }
      }
      try (var storage = LevelStorageSource.createDefault(out).validateAndCreateAccess("world")) {
         var packs = ServerPacksSource.createPackRepository(storage);
         var stem = load(packs, read, bonus);
         var server = new OfflineServer(storage, packs, stem, read);
         // Closing a server ends executors the next one needs, so they all stay open until exit.
         server.open(storage);
         if (pack != null) {
            describe(out.resolve("generators.txt"), server.getWorldGenSettings(), stem.registries().compositeAccess());
         }
         var at = stem.worldDataAndGenSettings().data().overworldData().getRespawnData().pos();
         Files.writeString(out.resolve("spawn.txt"), at.getX() + " " + at.getY() + " " + at.getZ() + "\n");
         try (var levels = new PrintWriter(Files.newBufferedWriter(out.resolve("levels.txt")))) {
            for (var level : server.getAllLevels()) {
               levels.println(level.dimension().identifier() + " flat " + level.isFlat() + " debug " + server.getWorldData().isDebugWorld()
                  + " sea_level " + level.getSeaLevel());
            }
         }
         if (bonus) {
            server.saveEverything(false, true, true);
         }
      }
      // A bonus chest is in the saved chunks. Nothing else needs the world.
      if (!bonus) {
         delete(out.resolve("world"));
      }
   }

   /** What each dimension's generator answers for heights, structure sets and features. */
   private static void describe(Path file, WorldGenSettings saved, HolderLookup.Provider registries) throws IOException {
      try (var out = new PrintWriter(Files.newBufferedWriter(file))) {
         for (var entry : saved.dimensions().dimensions().entrySet()) {
            var generator = entry.getValue().generator();
            // Noise terrain takes a while and has probes of its own. A world of
            // one biome is only asked where its strongholds are.
            boolean noise = generator instanceof NoiseBasedChunkGenerator;
            if (noise && generator.getBiomeSource().possibleBiomes().size() > 1) {
               continue;
            }
            var type = entry.getValue().type().value();
            var height = LevelHeightAccessor.create(type.minY(), type.height());
            var random = RandomState.createForGenerator(registries.lookupOrThrow(Registries.NOISE), saved.options().seed(), generator, height);
            out.println("dimension " + entry.getKey().identifier());
            var structures = generator.createState(registries.lookupOrThrow(Registries.STRUCTURE_SET), random, saved.options().seed());
            for (var set : structures.possibleStructureSets()) {
               if (set.value().placement() instanceof ConcentricRingsStructurePlacement rings) {
                  for (var at : structures.getRingPositionsFor(rings)) {
                     out.println("ring " + at.x() + " " + at.z());
                  }
               }
            }
            if (noise) {
               continue;
            }
            out.println("sea_level " + generator.getSeaLevel());
            out.println("min_y " + generator.getMinY());
            out.println("depth " + generator.getGenDepth());
            out.println("spawn_height " + generator.getSpawnHeight(height));
            for (var kind : Heightmap.Types.values()) {
               out.println("free_height " + kind + " " + generator.getFirstFreeHeight(0, 0, kind, height, random));
            }
            var column = generator.getBaseColumn(0, 0, height, random);
            out.print("column");
            for (int y = type.minY(); y < type.minY() + type.height(); y++) {
               var state = column.getBlock(y);
               out.print(state == NoiseColumn.SOLID ? " solid" : " " + Block.getId(state));
            }
            out.println();
            for (var set : structures.possibleStructureSets()) {
               out.println("set " + set.getRegisteredName());
            }
            for (var biome : generator.getBiomeSource().possibleBiomes()) {
               out.println("biome " + biome.getRegisteredName());
               var steps = generator.getBiomeGenerationSettings(biome).features();
               for (int step = 0; step < steps.size(); step++) {
                  for (var feature : steps.get(step)) {
                     String name = feature.unwrapKey().map(key -> key.identifier().toString()).orElseGet(() ->
                        PlacedFeature.DIRECT_CODEC.encodeStart(RegistryOps.create(JsonOps.INSTANCE, registries),
                           feature.value()).getOrThrow().toString());
                     out.println("feature " + step + " " + name);
                  }
               }
            }
         }
      }
   }

   private static void delete(Path folder) throws IOException {
      try (var tree = Files.walk(folder)) {
         for (Path path : tree.sorted(Comparator.reverseOrder()).toList()) {
            Files.delete(path);
         }
      }
   }

   private static WorldStem load(PackRepository packs, DedicatedServerSettings settings, boolean bonus) {
      var config = new WorldLoader.InitConfig(
         new WorldLoader.PackConfig(packs, WorldDataConfiguration.DEFAULT, false, true),
         Commands.CommandSelection.DEDICATED, settings.getProperties().functionPermissions);
      return WorldLoader.load(config, context -> {
         var dimensions = settings.getProperties().createDimensions(context.datapackWorldRegistries())
            .bake(context.datapackDimensions().lookupOrThrow(Registries.LEVEL_STEM));
         var worldSettings = new LevelSettings("Presets", GameType.SURVIVAL,
            new LevelSettings.DifficultySettings(Difficulty.EASY, false, false), true, context.dataConfiguration());
         var data = new PrimaryLevelData(worldSettings, dimensions.specialWorldProperty(), Lifecycle.stable());
         var options = settings.getProperties().worldOptions.withBonusChest(bonus);
         return new WorldLoader.DataLoadOutput<>(
            new LevelDataAndDimensions.WorldDataAndGenSettings(data,
               new WorldGenSettings(options, new WorldDimensions(dimensions.dimensions()))),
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
