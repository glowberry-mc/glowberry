import java.io.PrintWriter;
import java.nio.file.Files;
import java.nio.file.Path;
import java.util.ArrayList;
import java.util.List;
import java.util.Optional;
import net.minecraft.SharedConstants;
import net.minecraft.core.Holder;
import net.minecraft.core.registries.BuiltInRegistries;
import net.minecraft.gametest.framework.GameTestServer;
import net.minecraft.nbt.CompoundTag;
import net.minecraft.nbt.TagParser;
import net.minecraft.server.Bootstrap;
import net.minecraft.server.level.ServerLevel;
import net.minecraft.server.packs.repository.ServerPacksSource;
import net.minecraft.world.Difficulty;
import net.minecraft.world.entity.Entity;
import net.minecraft.world.entity.player.Player;
import net.minecraft.world.level.GameType;
import net.minecraft.world.level.Level;
import net.minecraft.world.level.block.Blocks;
import net.minecraft.world.level.block.entity.SpawnerBlockEntity;
import net.minecraft.world.level.gameevent.BlockPositionSource;
import net.minecraft.world.level.gameevent.GameEvent;
import net.minecraft.world.level.gameevent.GameEventListener;
import net.minecraft.world.level.gameevent.PositionSource;
import net.minecraft.world.level.levelgen.LegacyRandomSource;
import net.minecraft.world.level.storage.LevelStorageSource;
import net.minecraft.world.level.storage.TagValueOutput;
import net.minecraft.world.phys.Vec3;

/** Ticks ordinary spawners described by a script and records all they do. */
public final class SpawnerProbe {
    static PrintWriter out;
    static ServerLevel world;
    static final List<String> heard = new ArrayList<>();
    static LegacyRandomSource random = new LegacyRandomSource(0);

    public static void main(String[] args) {
        try {
            SharedConstants.tryDetectVersion();
            Bootstrap.bootStrap();
            var storage = LevelStorageSource.createDefault(Path.of("worlds")).createAccess("spawners");
            var server = GameTestServer.create(Thread.currentThread(), storage, ServerPacksSource.createPackRepository(storage),
                Optional.empty(), false, 1);
            var initialise = GameTestServer.class.getDeclaredMethod("initServer");
            initialise.setAccessible(true);
            initialise.invoke(server);
            world = server.overworld();
            RespawnProbe.prepare(world);
            command("fill 4 159 4 12 159 12 grass_block");
            var visitor = RespawnProbe.player(world, "Visitor", GameType.SURVIVAL);
            visitor.setPos(8.5, 160, 5);
            world.addNewPlayer(visitor);
            var field = Level.class.getDeclaredField("random");
            field.setAccessible(true);
            field.set(world, random);
            var ear = RespawnProbe.SITE.above(2);
            world.getChunkAt(ear).getListenerRegistry(ear.getY() >> 4).register(new GameEventListener() {
                @Override public PositionSource getListenerSource() { return new BlockPositionSource(ear); }
                @Override public int getListenerRadius() { return 16; }
                @Override public boolean handleGameEvent(ServerLevel level, Holder<GameEvent> event, GameEvent.Context context, Vec3 pos) {
                    heard.add("event " + event.getRegisteredName() + " " + pos.x + " " + pos.y + " " + pos.z);
                    return false;
                }
            });
            out = new PrintWriter("spawners.txt");
            play(Path.of(args[0]));
            out.close();
            System.exit(0);
        } catch (Throwable failure) {
            failure.printStackTrace();
            System.exit(1);
        }
    }

    static void play(Path script) throws Exception {
        List<String> each = List.of(""), next = each;
        var lines = new ArrayList<String>();
        var all = new ArrayList<>(Files.readAllLines(script));
        all.add("case");
        for (var line : all) {
            if (line.isBlank() || line.startsWith("#")) continue;
            if (line.startsWith("each ")) next = List.of(line.substring(5).split(" "));
            else if (line.startsWith("case")) {
                if (!lines.isEmpty()) for (var word : each) plot(lines, word);
                lines.clear();
                each = next;
                next = List.of("");
                lines.add(line);
            } else lines.add(line);
        }
    }

    static void plot(List<String> lines, String word) throws Exception {
        world.getServer().setDifficulty(Difficulty.NORMAL, true);
        command("time set 6000");
        clean();
        CompoundTag nbt = null;
        var crowd = List.<String>of();
        var head = lines.getFirst().split(" ");
        out.println(lines.getFirst() + " " + word);
        for (var raw : lines.subList(1, lines.size())) {
            var line = raw.replace("%", word);
            if (line.startsWith("nbt ")) nbt = TagParser.parseCompoundFully(line.substring(4));
            else if (line.startsWith("merge ")) nbt.merge(TagParser.parseCompoundFully(line.substring(6)));
            else {
                out.println(line);
                if (line.startsWith("do crowd ")) crowd = List.of(line.split(" ")).subList(2, 4);
                else command(line.substring(3));
            }
        }
        world.updateSkyBrightness();
        RespawnProbe.awaitLight(world, 0, 0);
        nbt.putString("id", "minecraft:mob_spawner");
        out.println("nbt " + nbt);
        for (int seed = 0; seed < Integer.parseInt(head[3]); seed++) {
            clean();
            for (int i = 0; !crowd.isEmpty() && i < Integer.parseInt(crowd.get(0)); i++)
                command("summon " + crowd.get(1) + " " + (8.5 + i) + " 163 8.5 {NoAI:1b,NoGravity:1b,Tags:[old]}");
            world.setBlock(RespawnProbe.SITE, Blocks.AIR.defaultBlockState(), 2);
            world.setBlock(RespawnProbe.SITE, Blocks.SPAWNER.defaultBlockState(), 2);
            var spawner = (SpawnerBlockEntity) world.getBlockEntity(RespawnProbe.SITE);
            spawner.loadWithComponents(net.minecraft.world.level.storage.TagValueInput.create(
                net.minecraft.util.ProblemReporter.DISCARDING, world.registryAccess(), nbt));
            out.println("seed " + seed);
            for (int tick = 0; tick < Integer.parseInt(head[2]); tick++) {
                random.setSeed((seed * 64L + tick) * 104729L + 31);
                heard.clear();
                String failure = "";
                try {
                    SpawnerBlockEntity.serverTick(world, RespawnProbe.SITE, spawner.getBlockState(), spawner);
                } catch (RuntimeException broken) {
                    failure = " " + broken.getClass().getSimpleName();
                }
                out.println("t " + random.nextInt() + " " + spawner.saveWithoutMetadata(world.registryAccess()) + failure);
                heard.forEach(out::println);
                for (var entity : world.getAllEntities()) {
                    if (entity instanceof Player || entity.isPassenger() || !entity.addTag("seen") || entity.entityTags().contains("old")) continue;
                    print("mob", entity);
                }
            }
        }
    }

    static void print(String what, Entity entity) {
        var saved = TagValueOutput.createWithContext(net.minecraft.util.ProblemReporter.DISCARDING, world.registryAccess());
        entity.saveWithoutId(saved);
        var data = saved.buildResult();
        out.printf("%s %s %s %s %s %s %s %s%n", what, BuiltInRegistries.ENTITY_TYPE.getKey(entity.getType()), entity.getX(), entity.getY(),
            entity.getZ(), entity.getYRot(), data.getCompoundOrEmpty("equipment"), data.getCompoundOrEmpty("drop_chances"));
        for (var rider : entity.getPassengers()) print("rider", rider);
    }

    static void clean() {
        var gone = new ArrayList<Entity>();
        for (var entity : world.getAllEntities()) if (!(entity instanceof Player)) gone.add(entity);
        gone.forEach(Entity::discard);
    }

    static void command(String line) {
        var server = world.getServer();
        server.getCommands().performPrefixedCommand(server.createCommandSourceStack().withSuppressedOutput(), line);
    }
}
