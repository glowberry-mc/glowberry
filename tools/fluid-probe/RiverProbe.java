import java.io.PrintWriter;
import java.util.ArrayList;
import java.util.List;
import java.util.Random;
import net.minecraft.core.BlockPos;
import net.minecraft.core.registries.BuiltInRegistries;
import net.minecraft.server.level.ServerLevel;
import net.minecraft.world.entity.Entity;
import net.minecraft.world.entity.Mob;
import net.minecraft.world.entity.ai.goal.FloatGoal;
import net.minecraft.world.level.block.Block;
import net.minecraft.world.level.block.state.BlockState;
import net.minecraft.world.level.pathfinder.Path;
import net.minecraft.world.level.pathfinder.PathfindingContext;
import net.minecraft.world.level.pathfinder.WalkNodeEvaluator;
import net.minecraft.world.phys.AABB;
import net.minecraft.world.phys.Vec3;

/** Records which way mobs go when there is water or lava about, and whether they float in it. */
public final class RiverProbe {
    /** The layer mobs walk in. Rivers are dug into the ground below it. */
    static final int Y = 104;
    static final int WEST = 2, EAST = 38, NORTH = -10, SOUTH = 26, BED = Y - 5;
    static ServerLevel world;
    static PrintWriter out;
    /** Several servers can share the scenes out between them. */
    static int shard, shards = 1, scenes;

    public static void main(String[] args) {
        try {
            var server = StreamProbe.open("rivers");
            world = StreamProbe.world = server.overworld();
            StreamProbe.load();
            String part = args.length > 0 ? args[0] : "all";
            boolean all = part.equals("all");
            if (args.length > 1) {
                var share = args[1].split("/");
                shard = Integer.parseInt(share[0]);
                shards = Integer.parseInt(share[1]);
            }
            try (var file = new PrintWriter("rivers.txt")) {
                out = file;
                if (all || part.equals("costs")) costs();
                if (all || part.equals("cells")) cells();
                if (all || part.equals("shore")) shore();
                if (all || part.equals("far")) far();
                if (all || part.equals("aloft")) aloft();
                if (all || part.equals("routes")) routes();
                if (all || part.equals("crossings")) crossings();
                if (all || part.equals("floats")) floats(List.of("still", "stream"), new int[]{1, 4});
                if (all || part.equals("shallows")) floats(List.of("shallow", "low"), new int[]{1});
                if (all || part.equals("breath")) breath();
                if (file.checkError()) throw new IllegalStateException("Writing rivers.txt");
            }
            server.close();
        } catch (Exception failure) {
            failure.printStackTrace();
            System.exit(1);
        }
        System.exit(0);
    }

    // ---- scenes ----

    /** Path searches remember what they have seen until they are told. */
    static void put(BlockPos pos, BlockState state) {
        if (world.getBlockState(pos) == state) return;
        world.setBlock(pos, state, Block.UPDATE_SKIP_ALL_SIDEEFFECTS);
        world.getPathTypeCache().invalidate(pos);
    }

    static void fill(int x0, int y0, int z0, int x1, int y1, int z1, String name) {
        BlockState state = StreamProbe.state(name);
        for (var pos : BlockPos.betweenClosed(x0, y0, z0, x1, y1, z1)) {
            put(pos, state);
        }
        out.printf("fill %d %d %d %d %d %d %d%n", x0, y0, z0, x1, y1, z1, Block.getId(state));
    }

    /** A slab of ground with air above it, or false if the scene is another server's. */
    static boolean ground(String name) {
        if (scenes++ % shards != shard) return false;
        for (var e : world.getEntities((Entity) null, new AABB(-16, 0, -16, 48, 320, 32))) e.discard();
        out.printf("scene %s%n", name);
        fill(WEST, BED, NORTH, EAST, Y - 1, SOUTH, "stone");
        fill(WEST, Y, NORTH, EAST, Y + 4, SOUTH, "air");
        return true;
    }

    /** What ours has to be asked about: everything with a mind of its own. */
    static List<String> mobs() {
        var kinds = new ArrayList<String>();
        for (var type : BuiltInRegistries.ENTITY_TYPE) {
            String kind = BuiltInRegistries.ENTITY_TYPE.getKey(type).getPath();
            if (kind.equals("ender_dragon") || kind.equals("player")) continue;
            if (type.create(world, net.minecraft.world.entity.EntitySpawnReason.COMMAND) instanceof Mob) kinds.add(kind);
        }
        return kinds;
    }

    static Mob spawn(String kind, boolean young, double x, double y, double z) {
        return spawn(kind, young, ",Invulnerable:1b", x, y, z);
    }

    static Mob spawn(String kind, boolean young, String more, double x, double y, double z) {
        String nbt = "{PersistenceRequired:1b" + more + switch (kind) {
            case "slime", "magma_cube", "sulfur_cube" -> young ? ",Size:0" : ",Size:1";
            default -> "";
        } + "}";
        var mob = (Mob) StreamProbe.spawn(kind, x, y, z, nbt);
        if (young) mob.setBaby(true);
        mob.snapTo(x, y, z, 0, 0);
        return mob;
    }

    static boolean hasYoung(String kind) {
        if (kind.equals("slime") || kind.equals("magma_cube")) return true;
        var mob = spawn(kind, false, 0, 300, 0);
        mob.setBaby(true);
        return mob.isBaby();
    }

    // ---- routes ----

    record Trip(double x, double y, double z, int tx, int ty, int tz) {}

    /** One path for each kind of mob, planned from a standstill. */
    static void plan(List<String> kinds, List<Trip> trips) {
        for (var trip : trips) {
            out.printf("trip %s %s %s %d %d %d%n", trip.x, trip.y, trip.z, trip.tx, trip.ty, trip.tz);
            for (String name : kinds) {
                boolean young = name.startsWith("young ");
                String kind = young ? name.substring(6) : name;
                var mob = spawn(kind, young, trip.x, trip.y, trip.z);
                // It learns what it stands in by ticking.
                world.tickNonPassenger(mob);
                mob.snapTo(trip.x, trip.y, trip.z, 0, 0);
                mob.setDeltaMovement(Vec3.ZERO);
                mob.setOnGround(!world.getBlockState(BlockPos.containing(trip.x, trip.y - 0.01, trip.z)).getCollisionShape(world, BlockPos.ZERO).isEmpty());
                Path path = mob.getNavigation().createPath(new BlockPos(trip.tx, trip.ty, trip.tz), 0);
                var line = new StringBuilder();
                if (path != null) for (int i = 0; i < path.getNodeCount(); i++) {
                    var at = path.getNodePos(i);
                    line.append(i == 0 ? "" : ";").append(at.getX()).append(',').append(at.getY()).append(',').append(at.getZ());
                }
                out.printf("path %s %b %s%n", name.replace(' ', '_'), path != null && path.canReach(), line);
                mob.discard();
            }
        }
    }

    /** What a search makes of each cell in and around every block, and of the room each size of mob takes. */
    static void cells() {
        if (!ground("cells")) return;
        var narrow = spawn("zombie", false, 5.5, Y, 5.5);
        var centre = new BlockPos(20, Y, 8);
        for (var block : BuiltInRegistries.BLOCK) {
            var line = new StringBuilder();
            for (int[] by : new int[][]{{0, 0, 0}, {0, -1, 0}, {1, 0, 0}, {1, -1, 0}, {1, 1, 0}, {1, 0, 1}, {1, -1, 1}, {1, 1, 1}, {2, 0, 0}, {0, 1, 0}, {0, -2, 0}}) {
                var at = centre.offset(by[0], by[1], by[2]);
                var before = world.getBlockState(at);
                put(at, block.defaultBlockState());
                line.append(' ').append(WalkNodeEvaluator.getPathTypeStatic(narrow, centre).name().toLowerCase());
                put(at, before);
            }
            out.printf("cell %d%s%n", Block.getId(block.defaultBlockState()), line);
        }
        narrow.discard();
        for (int i = 0; i < 12; i++) {
            var random = new Random(900 + i);
            ground("rooms" + i);
            for (int j = 0; j < 40; j++) {
                int x = 6 + random.nextInt(24), z = -4 + random.nextInt(24), y = Y - 1 + random.nextInt(4);
                fill(x, y, z, x + random.nextInt(2), y, z + random.nextInt(2), List.of("water", "lava", "stone", "air", "cactus", "fire", "honey_block", "oak_fence", "powder_snow", "rail", "oak_leaves", "wither_rose", "oak_trapdoor", "magma_block").get(random.nextInt(14)));
            }
            for (String name : List.of("silverfish", "zombie", "cow", "spider", "horse", "camel", "ravager", "iron_golem", "enderman", "young pig", "warden", "strider", "wolf")) {
                var mob = spawn(name.replace("young ", ""), name.startsWith("young "), 5.5, Y, 5.5);
                var context = new PathfindingContext(world, mob);
                var region = new net.minecraft.world.level.PathNavigationRegion(world, new BlockPos(-16, Y - 8, -16), new BlockPos(47, Y + 8, 31));
                for (int j = 0; j < 400; j++) {
                    look(name, mob, context, region, new WalkNodeEvaluator(), 6 + random.nextInt(24), Y - 1 + random.nextInt(4), -4 + random.nextInt(24));
                }
                mob.discard();
            }
        }
    }

    /** What a search makes of one cell and where it could go from there. */
    static void look(String name, Mob mob, PathfindingContext context, net.minecraft.world.level.PathNavigationRegion region, WalkNodeEvaluator evaluator, int x, int y, int z) {
        evaluator.setCanFloat(mob.getNavigation().canFloat());
        evaluator.setCanPassDoors(true);
        evaluator.prepare(region, mob);
        var type = evaluator.getPathTypeOfMob(context, x, y, z, mob);
        var line = new StringBuilder();
        float cost = mob.getPathfindingMalus(type);
        // Only what a search could be standing in has a way on.
        if (type != net.minecraft.world.level.pathfinder.PathType.OPEN && cost >= 0) {
            var from = new net.minecraft.world.level.pathfinder.Node(x, y, z);
            from.type = type;
            from.costMalus = cost;
            var next = new net.minecraft.world.level.pathfinder.Node[32];
            int count = evaluator.getNeighbors(next, from);
            for (int k = 0; k < count; k++) line.append(' ').append(next[k].x).append(',').append(next[k].y).append(',').append(next[k].z).append(',').append(next[k].costMalus);
        }
        evaluator.done();
        out.printf("room %s %d %d %d %s%s%n", name.replace(' ', '_'), x, y, z, type.name().toLowerCase(), line);
    }

    /** The same for those at home on land and in water, which plan with rules of their own. */
    static void shore() throws Exception {
        for (int i = 0; i < 12; i++) {
            var random = new Random(1900 + i);
            if (!ground("shore" + i)) continue;
            for (int j = 0; j < 50; j++) {
                int x = 6 + random.nextInt(24), z = -4 + random.nextInt(24), y = Y - 1 + random.nextInt(3);
                String what = List.of("water", "water", "water", "stone", "air", "lily_pad", "big_dripleaf", "oak_trapdoor", "oak_fence", "lava", "oak_slab").get(random.nextInt(11));
                if (what.equals("lily_pad")) {
                    fill(x, Y - 1, z, x, Y - 1, z, "water");
                    fill(x, Y, z, x, Y, z, what);
                } else fill(x, y, z, x + random.nextInt(3), y + random.nextInt(2), z + random.nextInt(3), what);
            }
            for (String name : List.of("frog", "turtle", "axolotl", "drowned")) {
                var mob = spawn(name, false, 5.5, Y, 5.5);
                var context = new PathfindingContext(world, mob);
                var region = new net.minecraft.world.level.PathNavigationRegion(world, new BlockPos(-16, Y - 8, -16), new BlockPos(47, Y + 8, 31));
                var field = net.minecraft.world.entity.ai.navigation.PathNavigation.class.getDeclaredField("nodeEvaluator");
                field.setAccessible(true);
                var own = (WalkNodeEvaluator) field.get(mob.getNavigation());
                for (int j = 0; j < 400; j++) {
                    look(name, mob, context, region, own, 6 + random.nextInt(24), Y - 2 + random.nextInt(5), -4 + random.nextInt(24));
                }
                mob.discard();
            }
        }
    }

    static List<String> everyone() {
        var names = new ArrayList<String>();
        for (String kind : mobs()) {
            names.add(kind);
            if (hasYoung(kind)) names.add("young " + kind);
        }
        return names;
    }

    /** What each kind of mob makes of the ground it plans over. */
    static void costs() {
        for (String name : everyone()) {
            boolean young = name.startsWith("young ");
            var mob = spawn(young ? name.substring(6) : name, young, 20.5, Y, 8.5);
            world.tickNonPassenger(mob);
            var line = new StringBuilder();
            for (var kind : net.minecraft.world.level.pathfinder.PathType.values())
                if (mob.getPathfindingMalus(kind) != kind.getMalus()) line.append(' ').append(kind.name().toLowerCase()).append('=').append(mob.getPathfindingMalus(kind));
            out.printf("cost %s floats=%b walks=%b step=%s range=%s%s%n", name.replace(' ', '_'), mob.getNavigation().canFloat(),
                mob.getNavigation().canNavigateGround(), mob.maxUpStep(), mob.getAttributeValue(net.minecraft.world.entity.ai.attributes.Attributes.FOLLOW_RANGE), line);
            mob.discard();
        }
        for (var kind : net.minecraft.world.level.pathfinder.PathType.values()) out.printf("usual %s %s%n", kind.name().toLowerCase(), kind.getMalus());
    }

    /** Which goals are too far away. */
    static void far() {
        if (!ground("far")) return;
        fill(WEST, Y, 9, EAST - 2, Y + 3, 9, "stone");
        var trips = new ArrayList<Trip>();
        for (int x = 8; x <= 34; x += 2) trips.add(new Trip(3.5, Y, 8.5, x, Y, 8));
        for (int x = EAST - 1; x >= 8; x -= 2) trips.add(new Trip(3.5, Y, 8.5, x, Y, 11));
        plan(everyone(), trips);
    }

    /** Setting off in mid air. */
    static void aloft() {
        for (String below : List.of("water", "water[level=8]", "lava", "stone")) {
            if (!ground("aloft_" + below)) continue;
            fill(6, Y - 4, NORTH + 1, 20, Y - 1, SOUTH - 1, below);
            var trips = new ArrayList<Trip>();
            for (int up : new int[]{1, 4}) {
                trips.add(new Trip(12.5, Y + up, 8.5, 22, Y, 8));
                trips.add(new Trip(12.5, Y + up, 8.5, 18, Y - 3, 8));
            }
            plan(everyone(), trips);
        }
    }

    static void routes() {
        var everyone = everyone();
        for (String fluid : List.of("water", "lava")) for (int width : new int[]{1, 2, 3, 4, 6, 9}) for (int depth : new int[]{1, 3})
            for (int round : new int[]{1, 3, 6, 11, 99}) {
                if (depth == 3 && width != 2 && width != 4) continue;
                // The river runs north to south with its head `round` blocks to one side.
                if (!ground("river_" + fluid + "_" + width + "_" + depth + "_" + round)) continue;
                fill(12, Y - depth, Math.max(NORTH, 8 - round), 11 + width, Y - 1, SOUTH, fluid);
                var trips = new ArrayList<Trip>();
                trips.add(new Trip(9.5, Y, 8.5, 13 + width, Y, 8));
                if (round == 3 || round == 99) {
                    // From in the river, afloat and on its bed.
                    trips.add(new Trip(12.5, Y - 0.6, 10.5, 14 + width, Y, 12));
                    trips.add(new Trip(12.5, Y - depth, 10.5, 9, Y, 12));
                    // Towards a place in it.
                    trips.add(new Trip(8.5, Y, 11.5, 11 + width, Y - 1, 11));
                }
                plan(everyone, trips);
                if (round == 99) {
                    for (int away : new int[]{2, 5, 9}) {
                        fill(12, Y - 1, 8 - away, 11 + width, Y - 1, 8 - away, "oak_planks");
                        plan(everyone, List.of(new Trip(9.5, Y, 8.5, 13 + width, Y, 8)));
                        fill(12, Y - 1, 8 - away, 11 + width, Y - 1, 8 - away, fluid);
                    }
                }
            }
        // Ponds, puddles, falls and steps in no particular order.
        for (int i = 0; i < 60; i++) {
            var random = new Random(302 + i);
            if (!ground("ponds" + i)) continue;
            for (int j = 0; j < 14; j++) {
                int x = 6 + random.nextInt(24), z = -4 + random.nextInt(24);
                int w = random.nextInt(6), l = random.nextInt(8), depth = 1 + random.nextInt(3);
                String what = List.of("water", "water", "water", "water[level=3]", "lava", "stone", "air", "oak_slab[type=bottom,waterlogged=true]").get(random.nextInt(8));
                if (what.equals("stone")) fill(x, Y, z, x + w, Y + random.nextInt(2), z + l, what);
                else if (what.startsWith("oak_slab")) fill(x, Y - 1, z, x + w, Y - 1, z + l, what);
                else fill(x, Y - depth, z, x + w, Y - 1, z + l, what);
            }
            fill(4, Y, 7, 5, Y + 3, 9, "air");
            fill(4, Y - 1, 7, 5, Y - 1, 9, "stone");
            fill(32, Y, 7, 33, Y + 3, 9, "air");
            fill(32, Y - 1, 7, 33, Y - 1, 9, "stone");
            int near = 16 + random.nextInt(5);
            plan(everyone, List.of(new Trip(5.5, Y, 8.5, near, Y, 4 + random.nextInt(10)), new Trip(32.5, Y, 8.5, near, Y, 8)));
        }
    }

    // ---- crossings ----

    /** Keeps only the instinct to paddle. */
    static void paddler(Mob mob) {
        mob.removeAllGoals(goal -> !(goal instanceof FloatGoal));
    }

    static boolean hasGoals(Mob mob) {
        var found = new boolean[1];
        mob.removeAllGoals(goal -> { found[0] = true; return false; });
        return found[0];
    }

    /** Mobs on their way over, tick by tick. Those that sink don't paddle, so their crossing repeats. */
    static void crossings() {
        StreamProbe.minded = true;
        for (String fluid : List.of("water", "water[level=8]", "stream")) for (int width : new int[]{2, 5}) for (int depth : new int[]{1, 2, 3}) {
            if (!ground("cross_" + fluid + "_" + width + "_" + depth)) continue;
            if (!fluid.equals("stream")) fill(12, Y - depth, NORTH, 11 + width, Y - 1, SOUTH, fluid);
            else for (int z = 2; z <= 20; z++) {
                if (depth > 1) fill(12, Y - depth, z, 11 + width, Y - 2, z, "water[level=8]");
                fill(12, Y - 1, z, 11 + width, Y - 1, z, "water[level=" + Math.floorMod(z, 8) + "]");
            }
            for (String kind : List.of("zombie", "skeleton", "creeper", "husk", "iron_golem", "pig", "cow", "spider", "enderman", "wither_skeleton", "snow_golem"))
                for (int seed = 0; seed < 8; seed++) {
                    var mob = spawn(kind, false, 9.5, Y, 8.5);
                    paddler(mob);
                    mob.getRandom().setSeed(seed);
                    mob.setOnGround(true);
                    out.printf("cross %s %d%n", kind, seed);
                    for (int tick = 1; tick <= 160; tick++) {
                        if (mob.getNavigation().isDone() && mob.getX() < 12.5 + width) mob.getNavigation().moveTo(15.5 + width, Y, 8.5, 1);
                        world.tickNonPassenger(mob);
                        out.printf("at %s %s %s %b%n", mob.getX(), mob.getY(), mob.getZ(), mob.onGround());
                    }
                    mob.discard();
                }
        }
        StreamProbe.minded = false;
    }

    // ---- floating ----

    /** Every mob held over one spot, free to rise and sink. */
    static void floats(List<String> flows, int[] depths) {
        StreamProbe.minded = true;
        var everyone = everyone();
        for (String fluid : List.of("water", "lava")) for (String flow : flows) for (int depth : depths) {
            if (!ground("float_" + fluid + "_" + flow + "_" + depth)) continue;
            for (int z = NORTH + 1; z < SOUTH; z++) {
                String top = fluid + switch (flow) {
                    case "still" -> "";
                    case "stream" -> "[level=" + Math.floorMod(z, 4) + "]";
                    case "low" -> "[level=5]";
                    default -> "[level=6]";
                };
                fill(WEST + 1, Y - 1, z, EAST - 1, Y - 1, z, top);
                if (depth > 1) fill(WEST + 1, Y - depth, z, EAST - 1, Y - 2, z, fluid + (flow.equals("still") ? "" : "[level=8]"));
            }
            for (String name : everyone) {
                boolean young = name.startsWith("young ");
                String kind = young ? name.substring(6) : name;
                for (int seed = 0, seeds = 6; seed < seeds; seed++) {
                    var mob = spawn(kind, young, 20.5, Y - depth, 9.5);
                    // A mob without goals has a brain, with chances of its own that no seed reaches.
                    if (seed == 0 && !hasGoals(mob)) seeds = 24;
                    mob.getRandom().setSeed(seed);
                    var line = new StringBuilder();
                    for (int tick = 0; tick < 100 && !mob.isRemoved(); tick++) {
                        world.tickNonPassenger(mob);
                        mob.setPos(20.5, mob.getY(), 9.5);
                        mob.setDeltaMovement(0, mob.getDeltaMovement().y, 0);
                        line.append(' ').append((float) (mob.getY() - Y)).append(mob.onGround() ? "g" : "");
                    }
                    out.printf("float %s %d%s%n", name.replace(' ', '_'), seed, line);
                    mob.discard();
                }
            }
        }
        StreamProbe.minded = false;
    }

    // ---- breath ----

    /** The air and health of every mob held under water, tick by tick. */
    static void breath() {
        if (!ground("breath")) return;
        // Deep enough for a giant.
        fill(12, Y, 0, 28, Y + 15, 16, "water");
        for (String name : everyone()) {
            boolean young = name.startsWith("young ");
            var mob = spawn(young ? name.substring(6) : name, young, "", 20.5, Y + 1, 8.5);
            var line = new StringBuilder();
            for (int tick = 0; tick < 440 && !mob.isRemoved(); tick++) {
                world.tickNonPassenger(mob);
                mob.setPos(20.5, Y + 1, 8.5);
                mob.setDeltaMovement(Vec3.ZERO);
                line.append(' ').append(mob.getAirSupply()).append(',').append(mob.getHealth());
            }
            out.printf("breath %s%s%n", name.replace(' ', '_'), line);
            mob.discard();
        }
    }
}
