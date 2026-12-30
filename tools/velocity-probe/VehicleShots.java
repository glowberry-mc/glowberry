import java.io.PrintWriter;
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
            for (String other : List.of("snowball", "egg", "ender_pearl", "wind_charge")) {
                shot(world, player, area, out, kind, other, "normal", 1);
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
        world.getServer().getPlayerList().getPlayers().remove(player);
    }

    static void shot(ServerLevel world, ServerPlayer player, AABB area, PrintWriter out,
            String kind, String arrow, String test, double speed) {
        var server = world.getServer();
        java.util.function.Consumer<String> run = line ->
            server.getCommands().performPrefixedCommand(server.createCommandSourceStack(), line);
        player.setGameMode(test.startsWith("creative") || test.equals("both") ? GameType.CREATIVE : GameType.SURVIVAL);
        player.setPos(8.5, 100, 4.5);
        run.accept("gamerule tnt_explodes " + !(test.equals("off") || test.equals("creativeOff")));
        world.setRainLevel(test.equals("channeling") ? 1 : 0);
        world.setThunderLevel(test.equals("channeling") ? 1 : 0);
        String data = switch (test) {
            case "immune", "both", "immuneFlame" -> "{Invulnerable:1b}";
            case "cargo" -> "{Items:[{Slot:0b,id:'minecraft:apple',count:3}]}";
            default -> "{}";
        };
        run.accept("summon " + kind + " 8.5 100 8.5 " + data);
        var body = (VehicleEntity)world.getEntities(player, area).getFirst();
        Entity owner = player;
        if (test.equals("mob")) {
            run.accept("summon skeleton 8 100 3");
            owner = world.getEntities(player, area).getLast();
        }
        if (test.equals("mounted") || test.equals("returning")) {
            player.startRiding(body, true, false);
            body.positionRider(player);
        }
        if (test.equals("passenger") || test.equals("rider")) {
            run.accept("summon pig 8.5 101 8.5");
            var pig = world.getEntities(player, area).getLast();
            pig.startRiding(body, true, false);
            body.positionRider(pig);
            out.println("seat " + kind + " " + pig.position());
        }
        String item = arrow.equals("trident") ? "trident" : "bow";
        String field = arrow.equals("trident") ? "item" : "weapon";
        String props = switch (test) {
            case "flame", "off", "creativeOff", "immuneFlame" -> "Fire:100s";
            case "returning" -> "LeftOwner:1b";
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
                box.setItem(0, new ItemStack(Items.ARROW));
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
            var e = (Projectile)world.getEntities(player, area).stream()
                .filter(x -> ThrowProbe.name(x).equals(arrow)).findFirst().orElseThrow();
            if (!test.equals("normal") && !test.equals("dispenser")) e.setOwner(owner);
            // Remove the random critical bonus for the Piercing comparison.
            if (test.equals("pierce")) ((net.minecraft.world.entity.projectile.arrow.AbstractArrow)e).setCritArrow(false);
            if (test.startsWith("bow")) speed = e.getDeltaMovement().length();
            e.setPos(8.5, test.equals("rider") ? 100.7 : 100.2, 7.8 - speed * 0.5);
            e.setDeltaMovement(0, 0, speed);
            world.tickNonPassenger(e);
            out.printf("%s %s %s %s %s %s %s %.5f %.5f %d %d %s %s%n", kind, arrow, test, speed,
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
