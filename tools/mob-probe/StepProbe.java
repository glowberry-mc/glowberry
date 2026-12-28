import java.io.PrintWriter;
import java.nio.file.Files;
import java.nio.file.Path;
import java.util.ArrayList;
import java.util.List;
import net.minecraft.SharedConstants;
import net.minecraft.core.BlockPos;
import net.minecraft.core.Holder;
import net.minecraft.core.registries.BuiltInRegistries;
import net.minecraft.network.protocol.Packet;
import net.minecraft.network.protocol.game.*;
import net.minecraft.server.Bootstrap;
import net.minecraft.server.MinecraftServer;
import net.minecraft.server.level.ServerLevel;
import net.minecraft.world.Difficulty;
import net.minecraft.world.entity.Entity;
import net.minecraft.world.entity.EntitySpawnReason;
import net.minecraft.world.entity.Mob;
import net.minecraft.world.entity.MoverType;
import net.minecraft.world.level.GameType;
import net.minecraft.world.level.block.Block;
import net.minecraft.world.level.gameevent.BlockPositionSource;
import net.minecraft.world.level.gameevent.GameEvent;
import net.minecraft.world.level.gameevent.GameEventListener;
import net.minecraft.world.level.gameevent.PositionSource;
import net.minecraft.world.level.gamerules.GameRules;
import net.minecraft.world.level.storage.LevelStorageSource;
import net.minecraft.world.phys.Vec3;

/**
 * Moves mobs and players by fixed amounts and writes down what somebody
 * standing by hears, along with the game events. The script is copied into
 * the recording, so the replay needs nothing else.
 */
public final class StepProbe {
    static final BlockPos SITE = new BlockPos(0, 100, 0);
    static PrintWriter out;
    static ServerLevel world;
    static Entity mover;
    static Listener walker, near, far;
    static final List<String> heard = new ArrayList<>();

    public static void main(String[] args) {
        try {
            SharedConstants.tryDetectVersion();
            Bootstrap.bootStrap();
            var storage = LevelStorageSource.createDefault(Path.of("worlds")).createAccess("steps");
            var server = RaidProbe.server = RaidProbe.create(storage);
            var initialise = MinecraftServer.class.getDeclaredMethod("createLevels");
            initialise.setAccessible(true);
            initialise.invoke(server);
            world = RaidProbe.world = server.overworld();
            RaidProbe.ticking.add(world);
            var rules = world.getGameRules();
            rules.set(GameRules.SPAWN_MOBS, false, server);
            rules.set(GameRules.ADVANCE_TIME, false, server);
            rules.set(GameRules.ADVANCE_WEATHER, false, server);
            rules.set(GameRules.RANDOM_TICK_SPEED, 0, server);
            server.setDifficulty(Difficulty.NORMAL, true);
            server.getPlayerList().setViewDistance(3);
            server.getPlayerList().setSimulationDistance(3);
            RaidProbe.command("time set noon");
            RaidProbe.force(world, 3);
            for (int x = -1; x <= 1; x++) for (int z = -1; z <= 1; z++) for (int y = 80; y <= 128; y += 16) {
                var at = new BlockPos(x * 16 + 8, y + 8, z * 16 + 8);
                world.getChunk(at).getListenerRegistry(at.getY() >> 4).register(new Ear(at));
            }
            walker = new Listener("Walker", 0.5, 100, 40.5);
            near = new Listener("Near", 0.5, 100, 3.5);
            far = new Listener("Far", 0.5, 100, 16.6);
            if (List.of(args).contains("illusions") || List.of(args).contains("impacts")) {
                far.player.setPos(3.5, 100, 0.5);
                for (int i = 0; i < 5; i++) tick();
                for (var client : List.of(near, far)) {
                    client.player.connection.chunkSender.sendNextChunks(client.player);
                    world.getChunkSource().move(client.player);
                }
            }
            for (var script : args) {
                try (var file = new PrintWriter(Files.newBufferedWriter(Path.of(Path.of(script).getFileName().toString())))) {
                    out = file;
                    if (script.equals("illusions")) illusions();
                    else if (script.equals("impacts")) impacts();
                    else if (script.equals("departures")) departures();
                    else play(Path.of(script));
                }
            }
        } catch (Throwable failure) {
            failure.printStackTrace();
            System.exit(1);
        }
        System.exit(0);
    }

    static boolean detailed;

    static void illusions() throws Exception {
        detailed = true;
        for (var mode : List.of("easy", "normal", "hard", "old", "reload", "player", "clear", "below", "edge", "above")) {
            clean();
            far.player.setPos(3.5, 100, 0.5);
            world.getServer().setDifficulty(switch (mode) {
                case "easy" -> Difficulty.EASY;
                case "normal", "old", "below", "edge", "above" -> Difficulty.NORMAL;
                default -> Difficulty.HARD;
            }, true);
            int time = switch (mode) {
                case "old" -> 3600000;
                case "below" -> 1199900;
                case "edge" -> 1199999;
                case "above" -> 1200100;
                default -> 0;
            };
            world.getChunk(SITE).setInhabitedTime(time);
            var types = net.minecraft.world.entity.EntityTypes.ILLUSIONER;
            var mob = MobProbe.placeMob(world, types.create(world, EntitySpawnReason.COMMAND), 0.5, 100, 0.5);
            var golem = MobProbe.placeMob(world, net.minecraft.world.entity.EntityTypes.IRON_GOLEM.create(world, EntitySpawnReason.COMMAND), 7, 100, 0);
            golem.setNoAi(true);
            walker.player.setPos(8, 100, 0);
            walker.player.setGameMode(GameType.SURVIVAL);
            walker.player.setPermanentlyInvulnerable(false);
            walker.player.removeAllEffects();
            mover = mob;
            out.println("case " + mode + " " + mob.getId() % 2 + " " + world.getCurrentDifficultyAt(SITE).getEffectiveDifficulty());
            hush();
            for (int i = 1; i <= (mode.equals("hard") ? 1250 : mode.equals("clear") ? 400 : 100); i++) {
                if (mode.equals("reload") && i == 12) {
                    var data = MobProbe.saveMob(world, mob);
                    mob.discard();
                    mob = types.create(world, EntitySpawnReason.COMMAND);
                    mob.load(net.minecraft.world.level.storage.TagValueInput.create(net.minecraft.util.ProblemReporter.DISCARDING, world.registryAccess(), data));
                    world.addFreshEntity(mob);
                    mover = mob;
                    out.println("reload " + mob.getId() % 2);
                }
                mob.setPos(0.5, 100, 0.5);
                mob.setDeltaMovement(Vec3.ZERO);
                if (mode.equals("clear") && i == 60) mob.removeAllEffects();
                mob.setTarget(mode.equals("player") || i >= 100 && i < 260 ? walker.player : golem);
                world.getChunk(SITE).setInhabitedTime(time);
                if (i == 45) mob.hurtServer(world, world.damageSources().generic(), 1);
                tick();
                if (i == 21) out.println("local " + world.getCurrentDifficultyAt(SITE).getEffectiveDifficulty());
                var blind = net.minecraft.world.effect.MobEffects.BLINDNESS;
                var hidden = mob.getEffect(net.minecraft.world.effect.MobEffects.INVISIBILITY);
                out.printf("tick %d %d %d %d %d%n", i, MobProbe.saveMob(world, mob).getIntOr("SpellTicks", -1),
                    hidden == null ? 0 : hidden.getDuration(), golem.hasEffect(blind) ? golem.getEffect(blind).getDuration() : 0,
                    walker.player.hasEffect(blind) ? walker.player.getEffect(blind).getDuration() : 0);
                heard.forEach(out::println);
                hush();
            }
        }
    }

    static void departures() throws Exception {
        detailed = true;
        RaidProbe.command("time set midnight");
        RaidProbe.command("fill -33 98 -33 33 98 33 stone strict");
        for (int x = -2; x <= 2; x++) for (int z = -2; z <= 2; z++) {
            if (Math.abs(x) <= 1 && Math.abs(z) <= 1) continue;
            var at = new BlockPos(x * 16 + 8, 104, z * 16 + 8);
            world.getChunk(at).getListenerRegistry(6).register(new Ear(at));
        }
        for (String kind : List.of("enderman", "shulker", "pig")) {
            for (String surface : List.of("fire", "cactus", "lava[level=7]", "drown")) {
                clean();
                RaidProbe.command("fill -14 99 -8 14 99 8 farmland strict");
                if (surface.equals("drown")) {
                    if (!kind.equals("pig")) continue;
                    RaidProbe.command("fill -2 110 0 0 110 0 water strict");
                } else RaidProbe.command("setblock 0 100 0 " + surface + " strict");
                var type = BuiltInRegistries.ENTITY_TYPE.stream()
                    .filter(t -> BuiltInRegistries.ENTITY_TYPE.getKey(t).getPath().equals(kind)).findFirst().orElseThrow();
                for (int n = 0; n < 128; n++) {
                    var mob = MobProbe.placeMob(world, (Mob)type.create(world, EntitySpawnReason.COMMAND), 0.5, 110, 0.5);
                    mover = mob;
                    if (kind.equals("pig") && n >= 64) mob.setPos(-1.5, 110, 0.5);
                    if (kind.equals("pig")) mob.setHealth(1);
                    if (surface.equals("drown")) mob.setAirSupply(-19);
                    if (kind.equals("shulker")) mob.setHealth(14);
                    mob.setDeltaMovement(kind.equals("pig") && n >= 64 ? 2 : 0, -11, 0);
                    hush();
                    if (kind.equals("shulker") && n >= 64) go(new Vec3(0, -11, 0));
                    world.tickNonPassenger(mob);
                    out.printf("case %s %s %d %s %s%n", kind, surface, n, mob.getHealth(),
                        BuiltInRegistries.BLOCK.getKey(world.getBlockState(SITE.below()).getBlock()).getPath());
                    report();
                    mob.discard();
                    world.setBlock(SITE.below(), net.minecraft.world.level.block.Blocks.FARMLAND.defaultBlockState(), 16);
                }
            }
        }
    }

    static void impacts() throws Exception {
        detailed = true;
        for (String fluid : List.of("lava[level=7]", "fire", "water", "air", "drown")) {
            for (int height : List.of(5, 10)) {
                clean();
                out.println("case " + fluid + " " + height);
                RaidProbe.command("summon cow 0.5 " + (100 + height) + " 0.5 {NoGravity:1b}");
                for (var e : world.getAllEntities()) if (e instanceof Mob) mover = e;
                tick();
                if (fluid.equals("drown")) {
                    RaidProbe.command("setblock 0 " + (101 + height) + " 0 water strict");
                    mover.setAirSupply(-19);
                } else if (fluid.equals("air")) mover.setRemainingFireTicks(40);
                else RaidProbe.command("setblock 0 100 0 " + fluid + " strict");
                mover.setDeltaMovement(0, -height - 1, 0);
                hush();
                for (int i = 0; i < 2; i++) {
                    tick();
                    var mob = (Mob) mover;
                    out.println("health " + mob.getHealth() + " " + mob.hurtTime + " " + mob.getAirSupply());
                    report();
                }
            }
        }
    }

    static void play(Path script) throws Exception {
        List<String> each = List.of(""), next = each;
        var lines = new ArrayList<String>();
        var all = new ArrayList<>(Files.readAllLines(script));
        all.add("case");
        for (var line : all) {
            line = line.strip();
            if (line.isEmpty() || line.startsWith("#")) continue;
            if (line.startsWith("case")) {
                for (var word : each) if (!lines.isEmpty()) plot(lines, word);
                lines.clear();
                each = next;
                next = List.of("");
                lines.add(line);
            } else if (line.startsWith("each ")) {
                next = line.equals("each mobs") ? mobs() : List.of(line.substring(5).split(" "));
            } else lines.add(line);
        }
    }

    /** Every living thing a world can hold, bar players. */
    static List<String> mobs() {
        var found = new ArrayList<String>();
        for (var type : BuiltInRegistries.ENTITY_TYPE) {
            var made = type.create(world, EntitySpawnReason.COMMAND);
            if (made instanceof Mob) found.add(BuiltInRegistries.ENTITY_TYPE.getKey(type).getPath());
        }
        java.util.Collections.sort(found);
        return found;
    }

    static void plot(List<String> lines, String word) throws Exception {
        clean();
        for (var raw : lines) {
            var line = raw.replace("%", word);
            out.println(line);
            var f = line.split(" ");
            switch (f[0]) {
                case "case" -> {}
                case "hatch" -> {
                    hatch(f[1] + "_spawn_egg");
                    report();
                }
                case "gear" -> gear(f[1]);
                case "blast" -> blast(f[1], f[2]);
                case "clock" -> out.println("phase " + mover.getId() + " " + mover.tickCount);
                case "seat" -> {
                    for (var rider : mover.getPassengers()) out.println("offset " + (rider.getY() - mover.getY()));
                }
                // set x y z block, relative to the site; fill takes two corners
                case "set" -> RaidProbe.command("setblock " + place(f, 1) + " " + f[4] + " strict");
                case "fill" -> RaidProbe.command("fill " + place(f, 1) + " " + place(f, 4) + " " + f[7] + " strict");
                case "cmd" -> { RaidProbe.command(line.substring(4)); tick(); report(); }
                // mob type x y z nbt
                case "mob" -> {
                    var ids = new java.util.HashSet<Integer>();
                    for (var entity : world.getAllEntities()) ids.add(entity.getId());
                    RaidProbe.command("summon " + f[1] + " " + place(f, 2) + " " + line.split(" ", 6)[5]);
                    for (var entity : world.getAllEntities()) if (!ids.contains(entity.getId()) && !entity.isPassenger()) mover = entity;
                    // Let it touch down and learn what it stands in.
                    RaidProbe.step();
                    hush();
                }
                // player x y z mode [sneak] [sprint] [swim] [fly] [heavy]
                case "player" -> {
                    var p = walker.player;
                    p.setGameMode(GameType.byName(f[4]));
                    p.setPos(real(f[1], 0), real(f[2], 1), real(f[3], 2));
                    p.getAbilities().flying = line.contains(" fly");
                    p.setNoGravity(!line.contains(" heavy"));
                    p.setShiftKeyDown(line.contains(" sneak"));
                    p.setSprinting(line.contains(" sprint"));
                    if (p.isShiftKeyDown()) p.connection.handlePlayerInput(new ServerboundPlayerInputPacket(
                        new net.minecraft.world.entity.player.Input(false, false, false, false, false, true, false)));
                    else p.connection.handlePlayerInput(new ServerboundPlayerInputPacket(net.minecraft.world.entity.player.Input.EMPTY));
                    mover = p;
                    RaidProbe.step();
                    hush();
                }
                // vel dx dy dz: what it is going at when it next looks around
                case "vel" -> mover.setDeltaMovement(new Vec3(Double.parseDouble(f[1]), Double.parseDouble(f[2]), Double.parseDouble(f[3])));
                // move times dx dy dz
                case "move" -> {
                    var by = new Vec3(Double.parseDouble(f[2]), Double.parseDouble(f[3]), Double.parseDouble(f[4]));
                    for (int i = 0; i < Integer.parseInt(f[1]); i++) { tick(); go(by); report(); }
                }
                // walk times dx dy dz ground, as the player's own client reports it
                case "walk" -> {
                    var by = new Vec3(Double.parseDouble(f[2]), Double.parseDouble(f[3]), Double.parseDouble(f[4]));
                    for (int i = 0; i < Integer.parseInt(f[1]); i++) { tick(); stride(by, f[5].equals("true")); report(); }
                }
                case "wait" -> { for (int i = 0; i < Integer.parseInt(f[1]); i++) { tick(); report(); } }
                default -> throw new IllegalArgumentException(line);
            }
        }
        out.println();
    }

    static void hatch(String item) {
        var player = walker.player;
        player.setGameMode(GameType.CREATIVE);
        player.setPos(1.5, 100, 0.5);
        RaidProbe.command("item replace entity Walker weapon.mainhand with " + item);
        var hand = net.minecraft.world.InteractionHand.MAIN_HAND;
        var hit = new net.minecraft.world.phys.BlockHitResult(new Vec3(0.5, 100, 0.5),
            net.minecraft.core.Direction.UP, SITE.below(), false);
        hush();
        player.gameMode.useItemOn(player, world, player.getItemInHand(hand), hand, hit);
    }

    // Read the hand before a first turn can change it.
    static void gear(String kind) {
        var cases = new ArrayList<>(List.of("", " {}", " {NoAI:1b}", " {equipment:{}}", " {equipment:{mainhand:{id:stick}}}"));
        if (kind.equals("skeleton")) cases.add(" egg");
        for (var data : cases) {
            int armed = 0;
            int trials = data.isEmpty() ? 128 : 1;
            for (int i = 0; i < trials; i++) {
                if (data.equals(" egg")) {
                    hatch(kind + "_spawn_egg[entity_data={id:'minecraft:" + kind + "',NoAI:1b}]");
                } else {
                    RaidProbe.command("summon " + kind + " 0.5 100 0.5" + data);
                }
                var mobs = new ArrayList<Mob>();
                for (var e : world.getAllEntities()) if (e instanceof Mob m) mobs.add(m);
                if (mobs.isEmpty()) throw new IllegalStateException(kind);
                for (var mob : mobs) {
                    if (!mob.isPassenger() && !mob.getMainHandItem().isEmpty()) armed++;
                    mob.discard();
                }
            }
            out.println("hand " + kind + " " + (data.isEmpty() ? "plain" : data.strip()) + " " + armed + " " + trials);
        }
    }

    // One tick of fuse catches riders before their first turn. Two gives them a seat first.
    static void blast(String kind, String fuse) throws Exception {
        boolean human = kind.equals("player");
        String data = "{NoGravity:1b,fuse:" + fuse + "s";
        if (!human) data += ",Passengers:[{id:" + kind + (kind.equals("pig") ? ",Invulnerable:1b" : "") + "}]";
        RaidProbe.command("summon tnt 0.5 110 0.5 " + data + "}");
        for (var e : world.getAllEntities()) if (e instanceof net.minecraft.world.entity.item.PrimedTnt) mover = e;
        Entity rider;
        if (human) {
            rider = walker.player;
            walker.player.setGameMode(GameType.SURVIVAL);
            walker.player.getAbilities().invulnerable = true;
            rider.setPos(mover.position());
            if (!rider.startRiding(mover, true, false)) throw new IllegalStateException("seat");
        } else rider = mover.getFirstPassenger();
        for (int i = 0; i < Integer.parseInt(fuse); i++) {
            hush();
            tick();
            report();
            var p = rider.position();
            var v = rider.getDeltaMovement();
            out.println("rider " + rider.isPassenger() + " " + p.x + " " + p.y + " " + p.z
                + " " + v.x + " " + v.y + " " + v.z);
        }
    }

    static void tick() throws Exception { RaidProbe.step(); }

    static void go(Vec3 by) { mover.move(MoverType.SELF, by); }

    static void stride(Vec3 by, boolean ground) throws Exception {
        var p = walker.player;
        var listener = net.minecraft.server.network.ServerGamePacketListenerImpl.class;
        for (var name : new String[]{"awaitingPositionFromClient", "receivedPositionThisTick"}) {
            var field = listener.getDeclaredField(name);
            field.setAccessible(true);
            if (field.getType() == boolean.class) field.setBoolean(p.connection, false);
            else field.set(p.connection, null);
        }
        var to = p.position().add(by);
        p.connection.handleMovePlayer(new ServerboundMovePlayerPacket.Pos(to.x, to.y, to.z, ground, false));
    }

    static void report() {
        var at = mover == null ? Vec3.ZERO : mover.position();
        out.print("t " + at.x + " " + at.y + " " + at.z + " " + (mover != null && mover.onGround()) + "\n");
        heard.forEach(out::println);
        heard.clear();
    }

    static void hush() { heard.clear(); }

    static void clean() throws Exception {
        var gone = new ArrayList<Entity>();
        for (var entity : world.getAllEntities()) if (!(entity instanceof net.minecraft.world.entity.player.Player)) gone.add(entity);
        gone.forEach(Entity::discard);
        mover = null;
        for (var c : List.of(walker, near, far)) {
            c.player.setGameMode(GameType.SPECTATOR);
            c.player.setPos(c.home);
            c.player.setDeltaMovement(Vec3.ZERO);
        }
        RaidProbe.command("fill -14 96 -8 14 98 8 air strict");
        RaidProbe.command("fill -14 99 -8 14 99 8 stone strict");
        RaidProbe.command("fill -14 100 -8 14 116 8 air strict");
        for (int i = 0; i < 3; i++) RaidProbe.step();
        hush();
    }

    static double real(String text, int axis) {
        return Double.parseDouble(text) + (axis == 1 ? SITE.getY() : 0);
    }

    static String place(String[] f, int from) {
        return f[from] + " " + (f[from + 1].contains(".") ? Double.toString(real(f[from + 1], 1)) : Integer.toString(Integer.parseInt(f[from + 1]) + SITE.getY()))
            + " " + f[from + 2];
    }

    record Ear(BlockPos at) implements GameEventListener {
        @Override public PositionSource getListenerSource() { return new BlockPositionSource(at); }
        @Override public int getListenerRadius() { return 16; }
        @Override public boolean handleGameEvent(ServerLevel level, Holder<GameEvent> event, GameEvent.Context context, Vec3 pos) {
            var where = BlockPos.containing(pos);
            if (where.getY() >> 4 != at.getY() >> 4 || where.getX() >> 4 != at.getX() >> 4 || where.getZ() >> 4 != at.getZ() >> 4) return false;
            var name = event.unwrapKey().orElseThrow().identifier().getPath();
            if (!name.startsWith("block_")) heard.add("event " + name + " " + pos.x + " " + pos.y + " " + pos.z + " "
                + (context.affectedState() == null ? "-" : BuiltInRegistries.BLOCK.getKey(context.affectedState().getBlock()).getPath()));
            return false;
        }
    }

    static final class Listener extends RaidProbe.Client {
        final Vec3 home;

        Listener(String name, double x, double y, double z) {
            super(name);
            home = new Vec3(x, y, z);
            join(world, x, y, z);
        }

        @Override public void send(Packet<?> packet, io.netty.channel.ChannelFutureListener listener, boolean flush) {
            if (detailed && mover != null) {
                if (packet instanceof ClientboundSetEntityDataPacket p && p.id() == mover.getId())
                    for (var entry : p.packedItems()) {
                        Object value = entry.value();
                        if (value instanceof List<?> list && !list.isEmpty()
                                && list.getFirst() instanceof net.minecraft.core.particles.ColorParticleOption colour)
                            value = colour.getRed() + "," + colour.getGreen() + "," + colour.getBlue() + "," + colour.getAlpha();
                        heard.add("meta " + name + " " + entry.id() + " " + value);
                    }
                if (packet instanceof ClientboundLevelParticlesPacket p) heard.add("particle " + name + " " + p.particle().getType());
                if (packet instanceof ClientboundDamageEventPacket p) heard.add("damage " + name + " " + p.sourceType().value().msgId());
                if (packet instanceof ClientboundAddEntityPacket p) heard.add("add " + name + " " + p.getType());
            }
            switch (packet) {
                case ClientboundBundlePacket bundle -> bundle.subPackets().forEach(this::send);
                case ClientboundAddEntityMotionPacket p -> {
                    if (this == walker && mover instanceof net.minecraft.world.entity.item.PrimedTnt)
                        heard.add("push " + p.impulse().x + " " + p.impulse().y + " " + p.impulse().z);
                }
                case ClientboundPlayerPositionPacket p -> {
                    if (this == walker && mover instanceof net.minecraft.world.entity.item.PrimedTnt)
                        heard.add("position " + p.change().position());
                }
                case ClientboundLevelParticlesPacket p -> {
                    if (p.particle() instanceof net.minecraft.core.particles.BlockParticleOption block)
                        heard.add("dust " + name + " " + Block.getId(block.getState()) + " " + p.x() + " " + p.y() + " " + p.z()
                            + " " + p.xDist() + " " + p.yDist() + " " + p.zDist() + " " + p.xMaxSpeed() + " " + p.count());
                }
                case ClientboundSoundPacket p -> heard.add("sound " + name.toLowerCase(java.util.Locale.ROOT) + " " + p.getSound().value().location().getPath() + " "
                    + p.getSource().getName() + " " + p.getX() + " " + p.getY() + " " + p.getZ() + " " + p.getVolume() + " " + p.getPitch());
                case ClientboundSoundEntityPacket p -> heard.add("voice " + name.toLowerCase(java.util.Locale.ROOT) + " " + p.getSound().value().location().getPath() + " "
                    + p.getSource().getName() + " " + p.getVolume() + " " + p.getPitch());
                default -> {}
            }
        }
    }
}
