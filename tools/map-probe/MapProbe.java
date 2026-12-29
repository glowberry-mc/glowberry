import com.mojang.serialization.Lifecycle;
import io.netty.buffer.Unpooled;
import java.nio.file.Files;
import java.nio.file.Path;
import java.util.Optional;
import net.minecraft.SharedConstants;
import net.minecraft.commands.Commands;
import net.minecraft.core.registries.Registries;
import net.minecraft.network.RegistryFriendlyByteBuf;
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
import net.minecraft.world.level.Level;
import net.minecraft.world.level.LevelSettings;
import net.minecraft.world.level.WorldDataConfiguration;
import net.minecraft.world.level.levelgen.WorldDimensions;
import net.minecraft.world.level.levelgen.WorldGenSettings;
import net.minecraft.world.level.levelgen.presets.WorldPresets;
import net.minecraft.world.level.storage.LevelDataAndDimensions;
import net.minecraft.world.level.storage.LevelStorageSource;
import net.minecraft.world.level.storage.PrimaryLevelData;

import java.io.PrintWriter;
import java.util.UUID;
import com.mojang.authlib.GameProfile;
import net.minecraft.core.BlockPos;
import net.minecraft.core.Direction;
import net.minecraft.core.component.DataComponents;
import net.minecraft.network.Connection;
import net.minecraft.network.protocol.PacketFlow;
import net.minecraft.network.protocol.game.ClientboundMapItemDataPacket;
import net.minecraft.server.level.ClientInformation;
import net.minecraft.server.level.ServerPlayer;
import net.minecraft.server.network.CommonListenerCookie;
import net.minecraft.server.network.ServerGamePacketListenerImpl;
import net.minecraft.world.InteractionHand;
import net.minecraft.world.entity.EquipmentSlot;
import net.minecraft.world.inventory.CartographyTableMenu;
import net.minecraft.world.inventory.ContainerLevelAccess;
import net.minecraft.world.item.ItemStack;
import net.minecraft.world.item.Items;
import net.minecraft.world.item.MapItem;
import net.minecraft.world.item.context.UseOnContext;
import net.minecraft.world.level.block.Blocks;
import net.minecraft.world.phys.BlockHitResult;
import net.minecraft.world.phys.Vec3;

public final class MapProbe {
   public static void main(String[] args) {
      try {
         run(args[0].equals("flat"));
      } catch (Exception error) {
         error.printStackTrace();
         System.exit(1);
      }
      System.exit(0);
   }

   private static void run(boolean flat) throws Exception {
      SharedConstants.tryDetectVersion();
      Bootstrap.bootStrap();
      var settings = new DedicatedServerSettings(Path.of("server.properties"));
      try (var storage = LevelStorageSource.createDefault(Path.of(".")).validateAndCreateAccess("world")) {
         var packs = ServerPacksSource.createPackRepository(storage);
         var server = new OfflineServer(storage, packs, loadWorld(packs, settings, flat), settings);
         try (var out = new PrintWriter("maps.txt")) {
            server.open(storage);
            var level = server.overworld();
            var profile = new GameProfile(new UUID(0, 1), "Explorer");
            var player = new ServerPlayer(server, level, profile, ClientInformation.createDefault());
            player.connection = new ServerGamePacketListenerImpl(server, new Connection(PacketFlow.SERVERBOUND),
               player, CommonListenerCookie.createInitial(profile, false));
            player.setGameMode(GameType.SURVIVAL);
            if (flat) {
               for (int x = 0; x < 16; x++) {
                  for (int d = 0; d <= x; d++) {
                     for (int z = 0; z < 16; z++) {
                        level.setBlock(new BlockPos(x, -40 - d, z), Blocks.WATER.defaultBlockState(), 2);
                     }
                  }
               }
               level.setBlock(new BlockPos(2,-60,-3), net.minecraft.core.registries.BuiltInRegistries.BLOCK.getValue(net.minecraft.resources.Identifier.withDefaultNamespace("red_banner")).defaultBlockState(), 2);
            }
            for (byte scale : new byte[]{0,1,2,3,4}) {
               var map = MapItem.create(level, 0, 0, scale, true, false);
               var data = MapItem.getSavedData(map, level);
               if (flat) data.toggleBanner(level, new BlockPos(2,-60,-3));
               player.setItemInHand(InteractionHand.MAIN_HAND, map);
               for (int t = 0; t < 20; t++) {
                  player.snapTo(t < 16 ? 0.5 : 24.5, 90, -0.5, 18 * t, 0);
                  map.getItem().inventoryTick(map, level, player, EquipmentSlot.MAINHAND);
                  record(level, player, map, scale + "-" + t, out);
               }
               for (var ingredient : new net.minecraft.world.item.Item[]{Items.PAPER, Items.MAP, Items.GLASS_PANE}) {
                  var menu = new CartographyTableMenu(1, player.getInventory(), ContainerLevelAccess.create(level, BlockPos.ZERO));
                  menu.getSlot(0).set(map.copy());
                  menu.getSlot(1).set(new ItemStack(ingredient));
                  var result = menu.getSlot(2).getItem().copy();
                  out.println("table " + scale + " " + ingredient + " " + result.getCount() + " " + result.get(DataComponents.MAP_POST_PROCESSING));
                  if (!result.isEmpty()) menu.getSlot(2).onTake(player, result);
               }
            }
            var framed = MapItem.create(level, 0, 0, (byte)0, true, false);
            var frame = new net.minecraft.world.entity.decoration.ItemFrame(level, new BlockPos(7, 91, 5), Direction.NORTH);
            frame.setItem(framed);
            frame.setRotation(3);
            var data = MapItem.getSavedData(framed, level);
            data.tickCarriedBy(player, framed, frame);
            out.println("frame " + data.getDecorations());
            var saved = net.minecraft.world.level.storage.TagValueOutput.createWithContext(
               net.minecraft.util.ProblemReporter.DISCARDING, level.registryAccess());
            frame.saveWithoutId(saved);
            var entity = saved.buildResult();
            entity.putString("id", "minecraft:item_frame");
            net.minecraft.nbt.NbtIo.write(entity, Path.of("frame.nbt"));
            var stone = new BlockPos(3, 90, 5);
            level.setBlock(stone, Blocks.LODESTONE.defaultBlockState(), 3);
            var compass = new ItemStack(Items.COMPASS);
            player.setItemInHand(InteractionHand.MAIN_HAND, compass);
            compass.useOn(new UseOnContext(player, InteractionHand.MAIN_HAND,
               new BlockHitResult(Vec3.atCenterOf(stone), Direction.UP, stone, false)));
            for (int t = 0; t < 2; t++) {
               compass.getItem().inventoryTick(compass, level, player, EquipmentSlot.MAINHAND);
               player.setLastDeathLocation(Optional.of(net.minecraft.core.GlobalPos.of(Level.NETHER, stone)));
               var playerData = net.minecraft.world.level.storage.TagValueOutput.createWithContext(
                  net.minecraft.util.ProblemReporter.DISCARDING, level.registryAccess());
               player.saveWithoutId(playerData);
               net.minecraft.nbt.NbtIo.write(playerData.buildResult(), Path.of("player-" + t + ".nbt"));
               out.println("compass " + compass.get(DataComponents.LODESTONE_TRACKER));
               level.removeBlock(stone, false);
            }
            if (flat) {
               var idle = MapItem.create(level, 0, 0, (byte)0, true, false);
               player.setItemInHand(InteractionHand.MAIN_HAND, idle);
               for (int t = 0; t < 30; t++) {
                  player.snapTo(0.5, 90, -0.5, 18 * Math.max(0, t - 11), 0);
                  idle.getItem().inventoryTick(idle, level, player, EquipmentSlot.MAINHAND);
                  record(level, player, idle, "idle-" + t, out);
               }
               var nether = server.getLevel(Level.NETHER);
               var diver = new ServerPlayer(server, nether, new GameProfile(new UUID(0, 2), "Diver"),
                  ClientInformation.createDefault());
               diver.connection = new ServerGamePacketListenerImpl(server, new Connection(PacketFlow.SERVERBOUND),
                  diver, CommonListenerCookie.createInitial(diver.getGameProfile(), false));
               var chart = MapItem.create(nether, 0, 0, (byte)0, true, false);
               diver.setItemInHand(InteractionHand.MAIN_HAND, chart);
               diver.snapTo(0.5, 70, -0.5, 90, 0);
               var source = server.createCommandSourceStack().withSuppressedOutput();
               for (int t = 0; t < 100; t++) {
                  int time = t < 40 ? t : 24000 * (t / 40) + 10 * t;
                  server.getWorldData().overworldData().setGameTime(time);
                  server.getCommands().performPrefixedCommand(source, "time set " + (time * 3));
                  chart.getItem().inventoryTick(chart, nether, diver, EquipmentSlot.MAINHAND);
                  out.println("spin " + time + " " + MapItem.getSavedData(chart, nether).getDecorations());
                  record(nether, diver, chart, "nether-" + t, out);
               }
               markers(nether, diver, "nether", out);
               markers(level, player, "overworld", out);
               markers(level, diver, "away", out);
               markers(nether, player, "return", out);
            } else {
               var outline = MapItem.create(level, 0, 0, (byte)2, true, true);
               MapItem.renderBiomePreviewMap(level, outline);
               Files.write(Path.of("outline.pixels"), MapItem.getSavedData(outline, level).colors);
            }
         } finally {
            server.close();
         }
      }
   }

   private static void markers(net.minecraft.server.level.ServerLevel origin, ServerPlayer player,
                               String name, PrintWriter out) throws Exception {
      var level = player.level();
      var chart = MapItem.create(origin, 0, 0, (byte)0, true, true);
      var data = MapItem.getSavedData(chart, level);
      var banner = new BlockPos(2, level.dimension() == Level.NETHER ? 90 : -60, -3);
      level.setBlock(banner, net.minecraft.core.registries.BuiltInRegistries.BLOCK.getValue(net.minecraft.resources.Identifier.withDefaultNamespace("red_banner")).defaultBlockState(), 2);
      var frame = new net.minecraft.world.entity.decoration.ItemFrame(level, new BlockPos(7, 91, 5), Direction.NORTH);
      frame.setItem(chart.copy());
      player.setItemInHand(InteractionHand.MAIN_HAND, chart);
      for (int t = 0; t < 46; t++) {
         level.getServer().getWorldData().overworldData().setGameTime(10 + t);
         player.snapTo(t < 30 ? 100 : 400, 90, 0, 90, 0);
         if (t == 0) data.toggleBanner(level, banner);
         if (t == 0 || t == 10 || t == 40) data.tickCarriedBy(player, frame.getItem(), frame);
         data.tickCarriedBy(player, chart, null);
         var sample = "markers-" + name + "-" + t;
         out.println("state " + sample + " " + data.getDecorations());
         record(level, player, chart, sample, out);
      }
   }

   private static void record(net.minecraft.server.level.ServerLevel level, ServerPlayer player,
                              ItemStack map, String name, PrintWriter out) throws Exception {
      var data = MapItem.getSavedData(map, level);
      var packet = (ClientboundMapItemDataPacket)data.getUpdatePacket(map.get(DataComponents.MAP_ID), player);
      Files.write(Path.of(name + ".pixels"), data.colors);
      if (packet != null) {
         var buffer = new RegistryFriendlyByteBuf(Unpooled.buffer(), level.registryAccess());
         ClientboundMapItemDataPacket.STREAM_CODEC.encode(buffer, packet);
         Files.write(Path.of(name + ".bin"), io.netty.buffer.ByteBufUtil.getBytes(buffer));
         buffer.release();
         out.println(name + " " + packet.decorations() + " " + packet.colorPatch());
      }
   }

   private static WorldStem loadWorld(PackRepository packs, DedicatedServerSettings settings, boolean flat) {
      var config = new WorldLoader.InitConfig(
         new WorldLoader.PackConfig(packs, WorldDataConfiguration.DEFAULT, false, true),
         Commands.CommandSelection.DEDICATED, settings.getProperties().functionPermissions);
      return WorldLoader.load(config, context -> {
         var dimensions = context.datapackWorldRegistries().lookupOrThrow(Registries.WORLD_PRESET)
            .getOrThrow(flat ? WorldPresets.FLAT : WorldPresets.NORMAL).value().createWorldDimensions()
            .bake(context.datapackDimensions().lookupOrThrow(Registries.LEVEL_STEM));
         var options = settings.getProperties().worldOptions;
         var worldSettings = new LevelSettings("Maps", GameType.SURVIVAL,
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
