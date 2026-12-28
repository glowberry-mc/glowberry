import java.util.ArrayList;
import java.util.LinkedHashMap;
import java.util.LinkedHashSet;
import java.util.List;
import java.util.Locale;
import java.util.Map;
import java.util.Set;

import net.minecraft.commands.arguments.blocks.BlockStateParser;
import net.minecraft.core.BlockPos;
import net.minecraft.core.Direction;
import net.minecraft.core.Holder;
import net.minecraft.core.registries.BuiltInRegistries;
import net.minecraft.network.protocol.game.ServerboundInteractPacket;
import net.minecraft.network.protocol.game.ServerboundUseItemOnPacket;
import net.minecraft.resources.Identifier;
import net.minecraft.server.level.ServerLevel;
import net.minecraft.server.level.ServerPlayer;
import net.minecraft.world.InteractionHand;
import net.minecraft.world.entity.Entity;
import net.minecraft.world.entity.player.Player;
import net.minecraft.world.item.BlockItem;
import net.minecraft.world.item.ItemStack;
import net.minecraft.world.level.block.Block;
import net.minecraft.world.level.block.Blocks;
import net.minecraft.world.level.block.state.BlockState;
import net.minecraft.world.level.block.state.properties.Property;
import net.minecraft.world.level.gameevent.GameEvent;
import net.minecraft.world.phys.BlockHitResult;
import net.minecraft.world.phys.Vec3;

/**
 * Tries every block with every sort of item, every entity with every sort of
 * item, and every block's own ticks, and writes down the game events each
 * one sends. A cell that sends none is left out.
 */
final class EventProbe {
    static final BlockPos AT = new BlockPos(8, 80, 8);
    static ServerLevel world;
    static ServerPlayer alice;
    static int sequence;

    /** One of each of these will do. */
    static final List<String> KINS = List.of("_spawn_egg", "_smithing_template", "_pottery_sherd", "_banner_pattern", "_nugget",
        "_ingot", "_helmet", "_chestplate", "_leggings", "_boots", "_sword", "_pickaxe", "_axe", "_shovel", "_hoe", "_spear", "_dye",
        "_boat", "_raft", "_minecart", "_harness", "_nautilus_armor", "_horse_armor", "_bundle", "_arrow", "_egg", "_potion");
    /** Blocks that something or other takes from a hand. */
    static final List<String> BLOCKS = List.of("stone", "candle", "white_candle", "poppy", "dandelion", "wither_rose", "torchflower", "sunflower",
        "oak_sapling", "moss_block", "hay_block", "white_carpet", "seagrass", "kelp", "bamboo", "cactus", "warped_fungus", "crimson_fungus",
        "flowering_azalea", "carved_pumpkin", "melon", "white_wool", "white_shulker_box", "white_banner", "sponge", "tnt", "iron_block", "snow_block",
        "lily_pad", "water_lily", "glow_lichen", "sculk_sensor", "chest", "torch", "skeleton_skull", "wheat_seeds", "golden_dandelion", "slime_block");

    static List<String> items() {
        var kept = new ArrayList<String>();
        kept.add("air");
        Set<String> met = new LinkedHashSet<>();
        for (var item : BuiltInRegistries.ITEM) {
            var name = BuiltInRegistries.ITEM.getKey(item).getPath();
            if (name.equals("air")) continue;
            if (item instanceof BlockItem) {
                if (BLOCKS.contains(name)) kept.add(name);
                continue;
            }
            var kin = KINS.stream().filter(name::endsWith).findFirst();
            // A saddle for one is as good as for another, but the first eggs aren't.
            if (kin.isPresent() && !met.add(kin.get()) && !name.equals("turtle_egg")) continue;
            kept.add(name);
        }
        return kept;
    }

    static ItemStack stack(String name) {
        return name.equals("air") ? ItemStack.EMPTY
            : new ItemStack(BuiltInRegistries.ITEM.getValue(Identifier.withDefaultNamespace(name)));
    }

    /** What has no bearing on what a click or a tick does. */
    static final List<String> SHAPES = List.of("facing", "axis", "rotation", "shape", "waterlogged", "north", "south", "east", "west",
        "up", "down", "distance", "persistent", "hinge", "orientation", "instrument", "vertical_direction", "attachment", "flower_amount", "segment_amount");

    /** The default state and each that differs from it in one property. */
    static List<BlockState> variants(Block block) {
        var all = new LinkedHashSet<BlockState>();
        all.add(block.defaultBlockState());
        for (var property : block.getStateDefinition().getProperties())
            if (!SHAPES.contains(property.getName())) vary(block.defaultBlockState(), property, all);
        return new ArrayList<>(all);
    }

    static <T extends Comparable<T>> void vary(BlockState state, Property<T> property, Set<BlockState> all) {
        for (var value : property.getPossibleValues()) all.add(state.setValue(property, value));
    }

    static void matrix(ServerLevel level, ServerPlayer player, String kind) throws Exception {
        world = level;
        alice = player;
        StandProbe.events();
        switch (kind) {
            case "uses" -> uses();
            case "taps" -> taps();
            case "grows" -> grows(true);
            case "beats" -> grows(false);
            case "shots" -> shots();
            default -> throw new IllegalArgumentException(kind);
        }
        wipe(true);
        discard();
        StandProbe.events.clear();
        for (var client : StandProbe.clients.values()) client.lines.clear();
    }

    static void put(BlockPos pos, BlockState state) {
        world.setBlock(pos, state, Block.UPDATE_CLIENTS | Block.UPDATE_SKIP_ALL_SIDEEFFECTS);
    }

    static void wipe(boolean wide) {
        int by = wide ? 7 : 3;
        for (var pos : BlockPos.betweenClosed(8 - by, 77, 8 - by, 8 + by, wide ? 112 : 84, 8 + by)) {
            var state = pos.getY() == 79 ? Blocks.STONE : Blocks.AIR;
            if (!world.getBlockState(pos).equals(state.defaultBlockState())) put(pos, state.defaultBlockState());
        }
        var box = new net.minecraft.world.level.levelgen.structure.BoundingBox(-16, 60, -16, 32, 120, 32);
        world.getBlockTicks().clearArea(box);
        world.getFluidTicks().clearArea(box);
    }

    static void discard() {
        for (int i = 0; i < 2; i++) for (var entity : StandProbe.entities()) entity.discard();
    }

    static void ready(String item) throws Exception {
        alice.stopRiding();
        alice.stopSleeping();
        alice.closeContainer();
        alice.stopUsingItem();
        alice.getInventory().clearContent();
        alice.setPos(8.5, 80, 5.5);
        alice.setDeltaMovement(Vec3.ZERO);
        alice.setHealth(20);
        alice.getFoodData().setFoodLevel(10);
        alice.removeAllEffects();
        alice.clearFire();
        var stack = stack(item);
        alice.getCooldowns().removeCooldown(alice.getCooldowns().getCooldownGroup(stack));
        alice.getInventory().setSelectedSlot(0);
        alice.getInventory().setItem(0, stack);
        StandProbe.accept(alice);
        StandProbe.events.clear();
        for (var client : StandProbe.clients.values()) client.lines.clear();
    }

    /** The events since the last look, in order. */
    static String outcome() {
        var text = String.join(" + ", StandProbe.events);
        StandProbe.events.clear();
        return text;
    }

    static String row(Entity source, BlockState affected, Holder<GameEvent> event, Vec3 pos) {
        return event.unwrapKey().orElseThrow().identifier().getPath() + " "
            + String.format(Locale.ROOT, "%.4f,%.4f,%.4f", pos.x, pos.y, pos.z) + " "
            + (source == null ? "-" : source instanceof Player ? StandProbe.names.getOrDefault(source.getId(), "player")
                : BuiltInRegistries.ENTITY_TYPE.getKey(source.getType()).getPath()) + " "
            + (affected == null ? "-" : BuiltInRegistries.BLOCK.getKey(affected.getBlock()).getPath());
    }

    interface Trial { void run() throws Exception; }

    /** What came of a few tries, or of many once one of them sent something. */
    static String tries(int few, int many, Trial trial) throws Exception {
        var seen = new java.util.TreeSet<String>();
        for (int i = 0; i < (seen.stream().anyMatch(s -> !s.isEmpty()) ? many : few); i++) {
            trial.run();
            seen.add(outcome());
        }
        if (seen.size() == 1 && seen.contains("")) return "";
        return String.join(" | ", seen);
    }

    static void uses() throws Exception {
        var items = items();
        StandProbe.out.println("I " + String.join(" ", items));
        var few = List.of("air", "shears", "bucket", "water_bucket", "lava_bucket", "powder_snow_bucket", "glass_bottle", "potion", "honey_bottle",
            "flint_and_steel", "fire_charge", "honeycomb", "wooden_axe", "wooden_shovel", "wooden_hoe", "brush", "bone_meal", "glowstone_dust",
            "redstone", "ink_sac", "glow_ink_sac", "white_dye", "candle", "poppy", "book", "written_book", "wheat_seeds", "ender_eye", "music_disc_13",
            "beef", "stone", "stick", "trial_key", "ominous_trial_key", "leather_boots", "lead");
        StandProbe.out.println("F " + String.join(" ", few));
        for (var block : BuiltInRegistries.BLOCK) {
            if (block.defaultBlockState().isAir()) continue;
            boolean first = true;
            if (alice.isDeadOrDying()) throw new IllegalStateException("Alice died before " + block);
            for (var state : variants(block)) {
                // A charged one would blow her up.
                if (state.is(Blocks.RESPAWN_ANCHOR) && state.getValue(net.minecraft.world.level.block.RespawnAnchorBlock.CHARGE) > 0) continue;
                var found = new LinkedHashMap<String, List<String>>();
                for (var item : first ? items : few) {
                    if (!first && !items.contains(item)) continue;
                    var said = tries(block == Blocks.COMPOSTER ? 24 : 2, 24, () -> {
                        put(AT, state);
                        ready(item);
                        var hit = new BlockHitResult(new Vec3(8.5, 80.9, 8), Direction.NORTH, AT, false);
                        alice.connection.handleUseItemOn(new ServerboundUseItemOnPacket(InteractionHand.MAIN_HAND, hit, ++sequence));
                        var said2 = List.copyOf(StandProbe.events);
                        alice.stopRiding();
                        alice.stopSleeping();
                        alice.closeContainer();
                        discard();
                        wipe(item.equals("bone_meal") || said2.stream().anyMatch(s -> s.contains("explode")) || state.is(Blocks.DRAGON_EGG));
                        StandProbe.events.clear();
                        StandProbe.events.addAll(said2);
                    });
                    if (!said.isEmpty()) found.computeIfAbsent(said, any -> new ArrayList<>()).add(item);
                }
                write("U " + BlockStateParser.serialize(state), found);
                first = false;
            }
        }
    }

    /** Shot at the block's north side and dropped on its top. A "!" turns the rule about breaking blocks off. */
    static final List<String> SHOTS = List.of("arrow", "arrow!", "arrow{Fire:200s,HasVisualFire:1b}", "arrow{Fire:200s,HasVisualFire:1b}!",
        "trident", "trident!", "snowball", "snowball!", "egg", "small_fireball", "wind_charge", "wind_charge!", "splash_potion", "llama_spit");
    static final List<String> FEW_SHOTS = List.of("arrow", "arrow{Fire:200s,HasVisualFire:1b}", "trident", "trident!", "snowball", "wind_charge", "splash_potion");

    static List<String> aimed(List<String> shots) {
        var all = new ArrayList<String>();
        for (var way : List.of("side", "top")) for (var shot : shots) all.add(way + ":" + shot);
        return all;
    }

    static void shots() throws Exception {
        StandProbe.out.println("clock " + world.getGameTime());
        StandProbe.out.println("I " + String.join(" ", aimed(SHOTS)));
        StandProbe.out.println("F " + String.join(" ", aimed(FEW_SHOTS)));
        var source = world.getServer().createCommandSourceStack().withSuppressedOutput();
        var commands = world.getServer().getCommands();
        alice.setPos(0.5, 80, 0.5);
        for (var block : BuiltInRegistries.BLOCK) {
            if (block.defaultBlockState().isAir()) continue;
            boolean first = true;
            for (var state : variants(block)) {
                var found = new LinkedHashMap<String, List<String>>();
                for (var shot : aimed(first ? SHOTS : FEW_SHOTS)) {
                    boolean side = shot.startsWith("side:");
                    var kind = shot.substring(shot.indexOf(':') + 1).replace("!", "");
                    commands.performPrefixedCommand(source, "gamerule projectiles_can_break_blocks " + !shot.endsWith("!"));
                    var data = kind.contains("{") ? kind.substring(kind.indexOf('{') + 1, kind.length() - 1) + "," : "";
                    var said = tries(1, 1, () -> {
                        put(AT, state);
                        StandProbe.events.clear();
                        commands.performPrefixedCommand(source, "summon " + kind.split("\\{")[0] + (side ? " 8.5 80.5 6.8 {" : " 8.5 82.2 8.5 {")
                            + data + "NoGravity:1b,Motion:" + (side ? "[0d,0d,1d]" : "[0d,-1d,0d]") + "}");
                        for (int i = 0; i < 4; i++) StandProbe.pass();
                        var left = world.getBlockState(AT);
                        discard();
                        var kept = new ArrayList<>(StandProbe.events);
                        if (left != state) kept.add("left " + BlockStateParser.serialize(left) + " - -");
                        wipe(kept.stream().anyMatch(s -> s.contains("explode") && !kind.startsWith("wind")));
                        StandProbe.events.clear();
                        StandProbe.events.addAll(kept);
                        for (var client : StandProbe.clients.values()) client.lines.clear();
                    });
                    if (!said.isEmpty()) found.computeIfAbsent(said, any -> new ArrayList<>()).add(shot);
                }
                write("S " + BlockStateParser.serialize(state), found);
                first = false;
            }
        }
        commands.performPrefixedCommand(source, "gamerule projectiles_can_break_blocks true");
    }

    /** A line for what was tried, then one for each thing that came of it. */
    static void write(String what, Map<String, List<String>> found) {
        StandProbe.out.println(what);
        for (var entry : found.entrySet())
            StandProbe.out.println(what + " @ " + String.join(" ", entry.getValue()) + " @ " + entry.getKey());
        StandProbe.out.flush();
    }

    static final List<String> VARIANTS = List.of("NoAI:1b", "NoAI:1b,Age:-2000,IsBaby:1b",
        "NoAI:1b,Health:3f,Tame:1b,Owner:[I;0,0,0,1]", "NoAI:1b,Tame:1b,Owner:[I;0,0,0,1],equipment:{saddle:{id:saddle}}");

    /** States of one sort of entity that change what a click does. */
    static final Map<String, List<String>> ODD = Map.ofEntries(
        Map.entry("mooshroom", List.of("Type:brown", "Type:brown,stew_effects:[{id:saturation,duration:7}]")),
        Map.entry("wolf", List.of("Tame:1b,Owner:[I;0,0,0,1],equipment:{body:{id:wolf_armor,components:{damage:20}}}",
            "Tame:1b,Sitting:1b,Owner:[I;0,0,0,1],equipment:{body:{id:wolf_armor,components:{damage:20}}}",
            "Owner:[I;0,0,0,2],equipment:{body:{id:wolf_armor}}")),
        Map.entry("happy_ghast", List.of("equipment:{body:{id:white_harness}}", "Age:-2000,equipment:{body:{id:white_harness}}")),
        Map.entry("horse", List.of("Tame:1b,equipment:{body:{id:iron_horse_armor}}")),
        Map.entry("llama", List.of("Tame:1b,Strength:3,ChestedHorse:1b,equipment:{body:{id:red_carpet}}")),
        Map.entry("donkey", List.of("Tame:1b,ChestedHorse:1b", "Tame:1b,InLove:600")),
        Map.entry("nautilus", List.of("Owner:[I;0,0,0,1],equipment:{body:{id:iron_nautilus_armor}}", "Owner:[I;0,0,0,2]")),
        Map.entry("copper_golem", List.of("weather_state:oxidized", "next_weather_age:-2L", "equipment:{mainhand:{id:stone}}")),
        Map.entry("snow_golem", List.of("Pumpkin:0b")),
        Map.entry("zombie_villager", List.of("active_effects:[{id:weakness,duration:100}]")),
        Map.entry("sulfur_cube", List.of("equipment:{body:{id:stone}}", "equipment:{body:{id:tnt}}")),
        Map.entry("allay", List.of("equipment:{mainhand:{id:stone}}")),
        Map.entry("armadillo", List.of("state:scared", "InLove:600")),
        Map.entry("sheep", List.of("Sheared:1b", "Color:14b")),
        Map.entry("cow", List.of("Age:6000", "InLove:600", "PersistenceRequired:1b,CustomName:hi")),
        Map.entry("cat", List.of("Owner:[I;0,0,0,2]", "Owner:[I;0,0,0,1],Sitting:1b")),
        Map.entry("parrot", List.of("Owner:[I;0,0,0,2]", "Owner:[I;0,0,0,1],Sitting:1b")),
        Map.entry("armor_stand", List.of("ShowArms:1b,equipment:{head:{id:iron_helmet},mainhand:{id:stick}}", "ShowArms:1b", "Marker:1b")),
        Map.entry("mannequin", List.of("equipment:{head:{id:iron_helmet}}")),
        Map.entry("interaction", List.of("response:1b")),
        Map.entry("item_frame", List.of("Item:{id:stone}", "Item:{id:stone},Fixed:1b", "Item:{id:filled_map}")),
        Map.entry("creeper", List.of("ignited:1b", "powered:1b")),
        Map.entry("panda", List.of("InLove:600", "MainGene:lazy")),
        Map.entry("dolphin", List.of("GotFish:1b")),
        Map.entry("bee", List.of("InLove:600")),
        Map.entry("strider", List.of("InLove:600", "Health:3f")));

    static void taps() throws Exception {
        var items = items();
        StandProbe.out.println("I " + String.join(" ", items));
        for (var type : BuiltInRegistries.ENTITY_TYPE) {
            var name = BuiltInRegistries.ENTITY_TYPE.getKey(type).getPath();
            if (List.of("player", "fishing_bobber", "lightning_bolt", "ender_dragon", "tnt", "wither").contains(name)) continue;
            var all = new ArrayList<>(VARIANTS);
            for (var odd : ODD.getOrDefault(name, List.of())) all.add("NoAI:1b," + odd);
            for (var data : all) {
                boolean living = type.create(world, net.minecraft.world.entity.EntitySpawnReason.COMMAND) instanceof net.minecraft.world.entity.LivingEntity;
                if (!living && VARIANTS.indexOf(data) > 0) continue;
                if (data.contains("saddle") && !type.builtInRegistryHolder().is(net.minecraft.tags.TagKey.create(
                    net.minecraft.core.registries.Registries.ENTITY_TYPE, Identifier.withDefaultNamespace("can_equip_saddle")))) continue;
                var found = new LinkedHashMap<String, List<String>>();
                for (var item : items) {
                    var said = tries(1, 12, () -> {
                        var source = world.getServer().createCommandSourceStack().withSuppressedOutput();
                        world.getServer().getCommands().performPrefixedCommand(source, "summon " + name + " 8.5 80 8.5 {" + data + "}");
                        ready(item);
                        var placed = StandProbe.entities();
                        if (placed.isEmpty()) return;
                        // What it wears makes no noise before its first turn.
                        for (int i = 0; i < 2; i++) placed.getFirst().tick();
                        StandProbe.events.clear();
                        alice.connection.handleInteract(new ServerboundInteractPacket(placed.getFirst().getId(), InteractionHand.MAIN_HAND,
                            new Vec3(0, 0.5, 0), false));
                        var kept = List.copyOf(StandProbe.events);
                        alice.stopRiding();
                        alice.closeContainer();
                        discard();
                        StandProbe.events.clear();
                        StandProbe.events.addAll(kept);
                    });
                    if (!said.isEmpty()) found.computeIfAbsent(said, any -> new ArrayList<>()).add(item);
                }
                write("T " + name + " {" + data + "}", found);
            }
        }
    }

    /** Beds that let one thing or another grow. */
    static final List<String> FLOORS = List.of("stone", "farmland[moisture=7]", "grass_block", "end_stone", "soul_sand", "sand", "water");

    static void grows(boolean random) throws Exception {
        StandProbe.out.println("I " + String.join(" ", FLOORS));
        for (var block : BuiltInRegistries.BLOCK) for (var state : variants(block)) {
            if (state.isAir() || random && !state.isRandomlyTicking()) continue;
            var found = new LinkedHashMap<String, List<String>>();
            for (var floor : FLOORS) {
                var bed = BlockStateParser.parseForBlock(BuiltInRegistries.BLOCK, floor, false).blockState();
                var seen = new java.util.TreeSet<String>();
                for (int i = 0; i < (random ? 400 : 6); i++) {
                    put(AT.below(), bed);
                    put(AT, state);
                    StandProbe.events.clear();
                    if (random) state.randomTick(world, AT, world.getRandom());
                    else state.tick(world, AT, world.getRandom());
                    for (var part : outcome().split(" \\+ ")) seen.add(part);
                    discard();
                    StandProbe.events.clear();
                    wipe(i % 50 == 0 || !random);
                }
                seen.remove("");
                if (!seen.isEmpty()) found.computeIfAbsent(String.join(" | ", seen), any -> new ArrayList<>()).add(floor);
            }
            write((random ? "G " : "B ") + BlockStateParser.serialize(state), found);
        }
    }
}
