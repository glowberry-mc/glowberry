import java.io.PrintWriter;
import net.minecraft.world.level.gameevent.BlockPositionSource;
import net.minecraft.world.level.gameevent.GameEvent;
import net.minecraft.world.level.gameevent.GameEventListener;
import net.minecraft.world.level.gameevent.PositionSource;
import net.minecraft.core.Holder;
import net.minecraft.world.phys.Vec3;
import java.util.List;
import net.minecraft.core.BlockPos;
import net.minecraft.core.Direction;
import net.minecraft.core.registries.BuiltInRegistries;
import net.minecraft.core.registries.Registries;
import net.minecraft.server.level.ServerLevel;
import net.minecraft.server.level.ServerPlayer;
import net.minecraft.util.ProblemReporter;
import net.minecraft.world.InteractionHand;
import net.minecraft.world.entity.Entity;
import net.minecraft.world.entity.EntityProcessor;
import net.minecraft.world.entity.EntitySpawnReason;
import net.minecraft.world.entity.EntityType;
import net.minecraft.world.entity.item.ItemEntity;
import net.minecraft.world.entity.projectile.Projectile;
import net.minecraft.world.entity.vehicle.VehicleEntity;
import net.minecraft.world.item.ItemStack;
import net.minecraft.world.item.Items;
import net.minecraft.world.item.enchantment.Enchantments;
import net.minecraft.world.level.GameType;
import net.minecraft.world.level.block.Blocks;
import net.minecraft.world.level.block.entity.DispenserBlockEntity;
import net.minecraft.world.level.block.state.properties.BlockStateProperties;
import net.minecraft.world.level.storage.TagValueOutput;
import net.minecraft.world.phys.AABB;

// Keep the incoming speed and distance fixed to separate impact from launch spread.
class VehicleShots {
    static final List<String> THROWS = List.of("ice_ball", "snowball", "egg", "ender_pearl", "wind_charge",
        "breeze_wind_charge", "splash_potion", "lingering_potion", "experience_bottle", "llama_spit");

    record Ear(PrintWriter out) implements GameEventListener {
        public PositionSource getListenerSource() { return new BlockPositionSource(new BlockPos(8, 100, 8)); }
        public int getListenerRadius() { return 16; }
        public boolean handleGameEvent(ServerLevel level, Holder<GameEvent> event, GameEvent.Context context, Vec3 pos) {
            out.println("heard " + event.unwrapKey().orElseThrow().identifier().getPath() + " " + pos);
            return false;
        }
    }

    static void record(ServerLevel world, ServerPlayer player, AABB area, PrintWriter out) {
        player.setNoGravity(true);
        world.getServer().getPlayerList().getPlayers().add(player);
        for (var key : BuiltInRegistries.ENTITY_TYPE.keySet()) {
            String kind = key.getPath();
            if (kind.endsWith("_boat") || kind.endsWith("_raft") || kind.endsWith("minecart")) {
                for (String arrow : List.of("arrow", "spectral_arrow", "trident")) {
                    shot(world, player, area, out, kind, arrow, "normal", 1);
                }
            }
        }
        for (String kind : List.of("oak_boat", "minecart")) {
            for (String arrow : List.of("arrow", "trident")) {
                for (String test : List.of("immune", "creative", "both", "mob", "mounted", "returning", "passenger", "rider",
                        "flame")) {
                    shot(world, player, area, out, kind, arrow, test, 1);
                }
                for (double speed : new double[]{0.5, 1.5, 2, 2.01, 3}) {
                    shot(world, player, area, out, kind, arrow, "speed", speed);
                }
            }
            for (String test : List.of("loyalty", "channeling", "impaling")) {
                shot(world, player, area, out, kind, "trident", test, 1);
            }
            for (String test : List.of("power", "punch", "repeat", "dispenser", "bow5", "bow10", "bow20",
                    "save", "pierce", "immuneFlame", "flameBow")) {
                shot(world, player, area, out, kind, "arrow", test, 1);
            }
        }
        for (String kind : List.of("chest_minecart", "hopper_minecart", "oak_chest_boat")) {
            shot(world, player, area, out, kind, "arrow", "cargo", 3);
        }
        shot(world, player, area, out, "tnt_minecart", "arrow", "off", 3);
        shot(world, player, area, out, "tnt_minecart", "arrow", "creativeOff", 1);
        shot(world, player, area, out, "tnt_minecart", "trident", "flame", 1);
        for (String test : List.of("flame", "off", "immuneFlame")) {
            shot(world, player, area, out, "tnt_minecart", "arrow", test, 1);
        }
        for (String test : List.of("litOff", "litImmuneOff", "credit")) {
            shot(world, player, area, out, "tnt_minecart", "arrow", test, 1);
        }
        for (String projectile : List.of("arrow", "trident")) {
            for (int age : new int[]{0, 8}) {
                double margin = age == 0 ? 0 : 0.3f;
                for (double height : new double[]{100.7, 100.70000008, 100.70000009}) {
                    shot(world, player, area, out, "minecart", projectile,
                        "edge:" + age + ":8.5:" + (height + margin) + ":0", 1);
                }
                for (double offset : new double[]{9e-8, 1.1e-7}) {
                    double x = 8.5 + 0.49f + margin + offset;
                    shot(world, player, area, out, "minecart", projectile,
                        "edge:" + age + ":" + x + ":100.2:0", 1);
                }
            }
            for (double vy : new double[]{1e-10, -1e-10}) {
                shot(world, player, area, out, "minecart", projectile, "edge:0:8.5:100.70000008:" + vy, 1);
            }
        }
        // With the full margin, compare direct contact with the clear path from the expanded box.
        shot(world, player, area, out, "minecart", "arrow", "edge:8:8.5:100.70000008:1e-10", 1);
        shot(world, player, area, out, "minecart", "arrow", "edge:8:8.5:100.70000009:1e-10", 1);
        for (String order : List.of("brc", "bcr", "rcb", "rbc", "crb", "cbr")) {
            shot(world, player, area, out, "oak_boat", "trident", order, 3);
        }
        for (String arrow : List.of("arrow", "trident")) {
            shot(world, player, area, out, "oak_boat", arrow, "shared", 1);
            shot(world, player, area, out, "oak_boat", arrow, "creativeAway", 1);
        }
        shot(world, player, area, out, "oak_boat", "trident", "vertical", 1);
        // Let the viewer track projectile events as well as level sounds.
        for (int i = 0; i < 80; i++) {
            player.doTick();
            player.connection.chunkSender.sendNextChunks(player);
            player.connection.chunkSender.onChunkBatchReceivedByClient(64);
        }
        world.getChunkAt(new BlockPos(8, 100, 8)).getListenerRegistry(6).register(new Ear(out));
        for (String projectile : THROWS) {
            for (var key : BuiltInRegistries.ENTITY_TYPE.keySet()) {
                String kind = key.getPath();
                if (kind.endsWith("_boat") || kind.endsWith("_raft") || kind.endsWith("minecart"))
                    shot(world, player, area, out, kind, projectile, "normal", 1);
            }
            for (String test : List.of("owner", "mounted", "shared", "returning", "sharedBack", "immune", "creative", "brc", "crb",
                    "edge:0:8.5:100.70000008:1e-10", "edge:0:8.5:100.70000009:0", "edge:8:9.290000111457672:100.2:0", "edge:8:9.290000131457672:100.2:0")) {
                shot(world, player, area, out, test.startsWith("edge:") ? "minecart" : "oak_boat", projectile, test, test.matches("[brc]{3}") ? 3 : 1);
            }
            if (!projectile.equals("ice_ball") && !projectile.equals("breeze_wind_charge") && !projectile.equals("llama_spit"))
                shot(world, player, area, out, "minecart", projectile, "dispenser", 1);
        }
        for (String projectile : List.of("wind_charge", "breeze_wind_charge")) {
            for (String kind : List.of("oak_boat", "minecart")) {
                shot(world, player, area, out, kind, projectile, "passenger", 1);
                shot(world, player, area, out, kind, projectile, "other", 1);
                if (kind.equals("minecart")) shot(world, player, area, out, kind, projectile, "returning", 1);
            }
        }
        for (String kind : List.of("oak_boat", "minecart")) {
            for (double speed : new double[]{0.5, 1.5, 2, 3})
                shot(world, player, area, out, kind, "ice_ball", "speed", speed);
            for (String type : List.of("tnt", "creeper", "charged", "mace")) {
                for (boolean ride : List.of(false, true)) {
                    blast(world, player, area, out, kind, type, ride);
                }
            }
            var server = world.getServer();
            for (String projectile : List.of("wind_charge", "breeze_wind_charge")) {
                server.getCommands().performPrefixedCommand(server.createCommandSourceStack(), "gamerule mob_griefing false");
                for (String test : List.of("mob", "player", "unowned"))
                    shot(world, player, area, out, kind, projectile, test, 1);
                server.getCommands().performPrefixedCommand(server.createCommandSourceStack(), "gamerule mob_griefing true");
            }
        }
        for (String target : List.of("pig", "item_frame", "painting")) {
            fixture(world, player, area, out, target, "llama_spit");
            for (int i = 0; i < 64; i++) fixture(world, player, area, out, target, "egg");
        }
        for (String type : List.of("arrow", "snowball")) {
            for (double vy : new double[]{-5e-8, -1.1e-7})
                shot(world, player, area, out, "minecart", type, "graze:0:8.5:" + (100 + (double)0.7f - vy * 0.5) + ":" + vy, 1);
        }
        for (int i = 0; i < 64; i++) shot(world, player, area, out, "minecart", "egg", "hatch", 1);
        // Changing dimension clears the viewer's tracked chunks.
        for (String kind : List.of("oak_boat", "minecart")) {
            for (String test : List.of("away", "creativeAway"))
                shot(world, player, area, out, kind, "llama_spit", test, 1);
        }
        for (String test : List.of("away", "dead", "offline")) shot(world, player, area, out, "minecart", "ender_pearl", test, 1);

    }

    static void blast(ServerLevel world, ServerPlayer player, AABB area, PrintWriter out,
            String kind, String type, boolean ride) {
        var server = world.getServer();
        java.util.function.Consumer<String> run = line ->
            server.getCommands().performPrefixedCommand(server.createCommandSourceStack(), line);
        player.setHealth(20);
        player.setGameMode(GameType.CREATIVE);
        player.setPos(8.5, 100, 4.5);
        run.accept("summon " + kind + " 8.5 100 8.5");
        var body = (VehicleEntity)world.getEntities(player, area).getFirst();
        if (ride) {
            player.startRiding(body, true, false);
            body.positionRider(player);
        }
        out.println("blast " + type + " " + kind + " " + ride);
        if (type.equals("charged") || type.equals("mace")) {
            run.accept("summon pig 8.5 100 6.5");
            var mob = (net.minecraft.world.entity.LivingEntity)world.getEntities(player, area).getLast();
            if (type.equals("mace")) {
                var mace = new ItemStack(Items.MACE);
                mace.enchant(world.registryAccess().lookupOrThrow(Registries.ENCHANTMENT).getOrThrow(Enchantments.WIND_BURST), 1);
                player.setItemInHand(InteractionHand.MAIN_HAND, mace);
                player.fallDistance = 5;
                player.setOnGround(false);
                player.attack(mob);
                player.fallDistance = 0;
                player.setItemInHand(InteractionHand.MAIN_HAND, ItemStack.EMPTY);
            } else {
                mob.addEffect(new net.minecraft.world.effect.MobEffectInstance(net.minecraft.world.effect.MobEffects.WIND_CHARGED, 100));
                mob.setNoGravity(true);
                mob.kill(world);
                for (int i = 0; i < 21 && !mob.isRemoved(); i++) world.tickNonPassenger(mob);
            }
        } else {
            if (type.equals("tnt")) {
                run.accept("summon tnt 8.5 100 0.8 {fuse:1,NoGravity:1b,Motion:[0d,0d,0d]}");
            } else {
                run.accept("summon creeper 8.5 100 2.8 {Fuse:1s,ignited:1b,NoAI:1b,NoGravity:1b}");
            }
            var explosive = world.getEntities(player, area).getLast();
            world.tickNonPassenger(explosive);
        }
        out.println("vehicle " + body.getDamage() + " " + body.getDeltaMovement());
        player.stopRiding();
        world.getEntities(player, area).forEach(Entity::discard);
    }

    static void fixture(ServerLevel world, ServerPlayer player, AABB area, PrintWriter out,
            String target, String type) {
        var server = world.getServer();
        java.util.function.Consumer<String> run = line ->
            server.getCommands().performPrefixedCommand(server.createCommandSourceStack(), line);
        run.accept("summon " + target + " 8.5 100 8.5 {facing:3b}");
        var centre = world.getEntities(player, area).getFirst().getBoundingBox().getCenter();
        run.accept("summon " + type + " 8.5 100.5 7");
        var shot = (Projectile)world.getEntities(player, area).getLast();
        shot.setOwner(player);
        shot.setPos(centre.x, centre.y, centre.z - 1);
        shot.setDeltaMovement(0, 0, 2);
        world.tickNonPassenger(shot);
        out.println("fixture " + target + " " + type + " " + shot.position() + " " +
            world.getEntities(player, area).stream().filter(x -> ThrowProbe.name(x).equals("chicken")).map(Entity::position).toList());
        world.getEntities(player, area).forEach(Entity::discard);
    }

    static void shot(ServerLevel world, ServerPlayer player, AABB area, PrintWriter out,
            String kind, String arrow, String test, double speed) {
        var server = world.getServer();
        java.util.function.Consumer<String> run = line ->
            server.getCommands().performPrefixedCommand(server.createCommandSourceStack(), line);
        out.println("shot " + kind + " " + arrow + " " + test);
        player.setHealth(20);
        player.setDeltaMovement(Vec3.ZERO);
        player.setGameMode(test.startsWith("creative") || test.equals("both") ? GameType.CREATIVE : GameType.SURVIVAL);
        player.setPos(8.5, 100, 4.5);
        run.accept("gamerule tnt_explodes " + !(test.equals("off") || test.endsWith("Off")));
        world.setRainLevel(test.equals("channeling") ? 1 : 0);
        world.setThunderLevel(test.equals("channeling") ? 1 : 0);
        String data = switch (test) {
            case "litOff" -> "{fuse:20}";
            case "litImmuneOff" -> "{fuse:20,Invulnerable:1b}";
            case "creativeAway" -> arrow.equals("llama_spit") ? "{}" : "{Invulnerable:1b}";
            case "immune", "both", "immuneFlame" -> "{Invulnerable:1b}";
            case "cargo" -> "{Items:[{Slot:0b,id:'minecraft:apple',count:3}]}";
            default -> "{}";
        };
        boolean overlap = test.matches("[brc]{3}");
        for (char part : (overlap ? test : "b").toCharArray()) {
            switch (part) {
                case 'b' -> run.accept("summon " + kind + " 8.5 100 8.5 " + data);
                case 'r' -> run.accept("summon ravager 8.5 100 8.5");
                case 'c' -> run.accept("summon chicken 8.5 100 8.3");
            }
        }
        var body = (VehicleEntity)world.getEntities(player, area).stream()
            .filter(VehicleEntity.class::isInstance).findFirst().orElseThrow();
        if (test.equals("credit")) run.accept("summon pig 9.5 100 8.5");
        Entity owner = player;
        String shooter = switch (arrow) {
            case "llama_spit" -> "llama";
            case "breeze_wind_charge" -> "breeze";
            default -> null;
        };
        if (test.equals("mob") || test.equals("owner") && shooter != null) {
            run.accept("summon " + (test.equals("mob") ? "skeleton" : shooter) + " 8 100 3");
            owner = world.getEntities(player, area).getLast();
        }
        if (test.equals("other") || test.startsWith("shared") || test.equals("mounted") || test.equals("returning")) {
            player.startRiding(body, true, false);
            body.positionRider(player);
        }
        if (test.startsWith("shared") || test.equals("passenger") || test.equals("rider")) {
            run.accept("summon pig 8.5 101 8.5");
            var pig = world.getEntities(player, area).getLast();
            pig.startRiding(body, true, false);
            body.positionRider(pig);
            out.println("seat " + kind + " " + pig.position());
        }
        String item = arrow.equals("trident") ? "trident" : "bow";
        String field = arrow.equals("trident") ? "item" : "weapon";
        String props = switch (test) {
            case "litOff", "litImmuneOff", "credit", "flame", "off", "creativeOff", "immuneFlame" -> "Fire:100s";
            case "returning", "sharedBack" -> "LeftOwner:1b";
            case "power", "punch", "impaling", "loyalty", "channeling" ->
                field + ":{id:'minecraft:" + item + "',count:1,components:{'minecraft:enchantments':{'" + test + "':1}}}";
            default -> "pickup:1b";
        };
        for (int i = 0; i < (test.equals("repeat") ? 3 : 1) && !body.isRemoved(); i++) {
            if (test.equals("dispenser")) {
                var pos = new BlockPos(2, 100, 2);
                var state = Blocks.DISPENSER.defaultBlockState().setValue(BlockStateProperties.FACING, Direction.SOUTH);
                world.setBlockAndUpdate(pos, state);
                var box = (DispenserBlockEntity)world.getBlockEntity(pos);
                box.setItem(0, new ItemStack(BuiltInRegistries.ITEM.getValue(net.minecraft.resources.Identifier.withDefaultNamespace(arrow))));
                state.tick(world, pos, world.getRandom());
            } else if (test.startsWith("bow") || test.equals("flameBow") || test.equals("pierce")) {
                boolean crossbow = test.equals("pierce");
                var bow = new ItemStack(crossbow ? Items.CROSSBOW : Items.BOW);
                var enchantments = world.registryAccess().lookupOrThrow(Registries.ENCHANTMENT);
                if (crossbow) bow.enchant(enchantments.getOrThrow(Enchantments.PIERCING), 1);
                if (test.equals("flameBow")) bow.enchant(enchantments.getOrThrow(Enchantments.FLAME), 1);
                player.setItemInHand(InteractionHand.MAIN_HAND, bow);
                player.setItemInHand(InteractionHand.OFF_HAND, new ItemStack(Items.ARROW));
                player.gameMode.useItem(player, world, bow, InteractionHand.MAIN_HAND);
                int draw = test.startsWith("bow") ? Integer.parseInt(test.substring(3)) : crossbow ? 25 : 10;
                for (int t = 0; t < draw; t++) player.doTick();
                player.releaseUsingItem();
                if (crossbow) player.gameMode.useItem(player, world, bow, InteractionHand.MAIN_HAND);
            } else {
                run.accept("summon " + arrow + " 8.5 100 7 {" + props + "}");
            }
            if (test.equals("dispenser") && world.getEntities(player, area).stream().anyMatch(x -> x instanceof ItemEntity)) {
                out.println("dispensed_item " + arrow);
                break;
            }
            var e = (Projectile)world.getEntities(player, area).stream()
                .filter(x -> ThrowProbe.name(x).equals(arrow)).findFirst().orElseThrow();
            if (!test.equals("normal") && !test.equals("unowned") && !test.equals("other") && !test.equals("dispenser")) e.setOwner(owner);
            // Remove the random critical bonus for the Piercing comparison.
            if (test.equals("pierce")) ((net.minecraft.world.entity.projectile.arrow.AbstractArrow)e).setCritArrow(false);
            if (test.startsWith("bow")) speed = e.getDeltaMovement().length();
            double vy = test.equals("vertical") || overlap ? 0.1 : 0;
            if (test.startsWith("edge:") || test.startsWith("graze:")) {
                String[] edge = test.split(":");
                e.setNoGravity(true);
                e.setPos(2, 110, 1);
                e.setDeltaMovement(0, 0, 1);
                for (int t = 0; t < Integer.parseInt(edge[1]); t++) world.tickNonPassenger(e);
                e.setPos(Double.parseDouble(edge[2]), Double.parseDouble(edge[3]), test.startsWith("graze:") ? 8.2 : 7.8 - speed * 0.5);
                vy = Double.parseDouble(edge[4]);
            } else {
                e.setPos(8.5, test.equals("rider") ? 100.7 : 100.2, 7.8 - speed * 0.5);
            }
            if (test.equals("creativeAway")) {
                player.teleportTo(server.getLevel(net.minecraft.world.level.Level.NETHER), 8, 80, 8, java.util.Set.of(), 0, 0, true);
            }
            if (test.equals("away")) player.teleportTo(server.getLevel(net.minecraft.world.level.Level.NETHER), 8, 80, 8, java.util.Set.of(), 0, 0, true);
            if (test.equals("dead")) player.setHealth(0);
            if (test.equals("offline")) {
                server.getPlayerList().remove(player);
                out.println("logout " + e.isRemoved());
            }
            e.setDeltaMovement(0, vy, speed);
            if (!e.isRemoved()) world.tickNonPassenger(e);
            if (arrow.equals("ender_pearl")) out.println("pearl " + test + " " + player.level().dimension() + " " + player.position() + " " + player.getHealth() + " " + player.isPassenger());
            if (test.equals("hatch")) out.println("chicks " + world.getEntities(player, area).stream()
                .filter(x -> ThrowProbe.name(x).equals("chicken")).map(Entity::position).toList());
            if (test.equals("away") && player.level() != world) player.teleportTo(world, 8, 100, 4, java.util.Set.of(), 0, 0, true);
            if (test.equals("creativeAway")) player.teleportTo(world, 8, 100, 4, java.util.Set.of(), 0, 0, true);
            if (kind.equals("tnt_minecart")) {
                var tag = TagValueOutput.createWithContext(ProblemReporter.DISCARDING, world.registryAccess());
                body.saveWithoutId(tag);
                out.println("fuse " + test + " " + tag.buildResult().getIntOr("fuse", -1));
            }
            if (overlap || test.equals("credit") || test.startsWith("shared") || test.equals("vertical")) {
                out.println("impact " + test + " " + e.getDeltaMovement().y);
                for (var target : world.getEntities(player, area)) {
                    if (target instanceof net.minecraft.world.entity.LivingEntity mob)
                        out.println("victim " + ThrowProbe.name(mob) + " " + mob.getHealth() + " " + (mob.getLastHurtByMob() == player));
                }
            }
            out.printf("%s %s %s %s %s %s %s %.12f %.5f %d %d %s %s%n", kind, arrow, test, speed,
                body.getDamage(), body.isRemoved(), e.isRemoved(), e.getZ(), e.getDeltaMovement().z,
                body.getRemainingFireTicks(), body.getPassengers().size(), body.getDeltaMovement(),
                world.getEntities(player, area).stream().filter(x -> x instanceof ItemEntity)
                    .map(x -> ((ItemEntity)x).getItem().toString()).toList());
            if (test.equals("channeling")) out.println("storm " + world.isThundering() + " " + world.canSeeSky(body.blockPosition()) + " " +
                world.getEntities(player, area).stream().map(ThrowProbe::name).toList());
            if (test.equals("loyalty") && arrow.equals("trident")) {
                for (int t = 0; t < 25 && !e.isRemoved(); t++) {
                    world.tickNonPassenger(e);
                    if (player.getBoundingBox().inflate(1).intersects(e.getBoundingBox())) e.playerTouch(player);
                }
                out.println("return " + e.isRemoved() + " " + e.getZ());
            }
            if (test.equals("save")) {
                var saved = TagValueOutput.createWithContext(ProblemReporter.DISCARDING, world.registryAccess());
                body.saveWithoutId(saved);
                var copy = (VehicleEntity)EntityType.loadEntityRecursive(body.getType(), saved.buildResult(), world,
                    EntitySpawnReason.LOAD, EntityProcessor.NOP);
                out.println("reload " + body.getDamage() + " " + copy.getDamage() + " " + copy.getHurtTime());
                for (var value : body.getEntityData().getNonDefaultValues())
                    out.println("late " + value.id() + " " + value.value());
            }
            e.discard();
            if (test.equals("repeat") && !body.isRemoved()) world.tickNonPassenger(body);
        }
        player.stopRiding();
        world.getEntities(player, area).forEach(Entity::discard);
    }
}
