import com.mojang.authlib.GameProfile;
import java.io.PrintWriter;
import net.minecraft.util.ProblemReporter;
import net.minecraft.world.level.storage.TagValueOutput;
import net.minecraft.world.entity.ai.attributes.Attributes;
import net.minecraft.world.item.enchantment.EnchantmentEffectComponents;
import java.nio.file.Path;
import java.util.Arrays;
import java.util.Optional;
import java.util.UUID;
import java.util.stream.Collectors;
import net.minecraft.SharedConstants;
import net.minecraft.core.BlockPos;
import net.minecraft.core.component.DataComponents;
import net.minecraft.core.registries.BuiltInRegistries;
import net.minecraft.core.registries.Registries;
import net.minecraft.gametest.framework.GameTestServer;
import net.minecraft.network.Connection;
import net.minecraft.network.protocol.PacketFlow;
import net.minecraft.resources.ResourceKey;
import net.minecraft.server.Bootstrap;
import net.minecraft.server.level.ClientInformation;
import net.minecraft.server.level.ServerLevel;
import net.minecraft.server.level.ServerPlayer;
import net.minecraft.server.network.CommonListenerCookie;
import net.minecraft.server.network.ServerGamePacketListenerImpl;
import net.minecraft.server.packs.repository.ServerPacksSource;
import net.minecraft.world.damagesource.CombatRules;
import net.minecraft.world.entity.EntitySpawnReason;
import net.minecraft.world.entity.EntityTypes;
import net.minecraft.world.entity.EquipmentSlot;
import net.minecraft.world.entity.player.Player;
import net.minecraft.world.inventory.AnvilMenu;
import net.minecraft.world.inventory.ContainerLevelAccess;
import net.minecraft.world.inventory.EnchantmentMenu;
import net.minecraft.world.inventory.GrindstoneMenu;
import net.minecraft.world.item.ItemStack;
import net.minecraft.world.item.Items;
import net.minecraft.world.item.enchantment.EnchantmentHelper;
import net.minecraft.world.item.enchantment.Enchantments;
import net.minecraft.world.level.block.Blocks;
import net.minecraft.world.level.storage.LevelStorageSource;

/** Records results from vanilla menus and combat rules without a network listener. */
public final class EnchantmentProbe {
    public static void main(String[] args) {
        try {
            SharedConstants.tryDetectVersion();
            Bootstrap.bootStrap();
            var storage = LevelStorageSource.createDefault(Path.of("worlds")).createAccess("enchantments");
            var packs = ServerPacksSource.createPackRepository(storage);
            var server = GameTestServer.create(Thread.currentThread(), storage, packs, Optional.empty(), false, 1);
            var initialise = GameTestServer.class.getDeclaredMethod("initServer");
            initialise.setAccessible(true);
            initialise.invoke(server);
            var world = server.overworld();
            var profile = new GameProfile(new UUID(0, 1), "EnchantProbe");
            var player = new ServerPlayer(server, world, profile, ClientInformation.createDefault());
            player.connection = new ServerGamePacketListenerImpl(server, new Connection(PacketFlow.SERVERBOUND), player,
                CommonListenerCookie.createInitial(profile, false));
            player.setGameMode(net.minecraft.world.level.GameType.SURVIVAL);
            try (var out = new PrintWriter("vanilla.tsv")) {
                if (args.length > 0 && args[0].equals("values")) {
                    values(out, world, Path.of(args[1]));
                } else if (args.length > 0 && args[0].equals("tools")) {
                    tools(out, world, Path.of(args[1]));
                } else if (args.length > 0 && args[0].equals("actions")) {
                    actions(out, world, player, Path.of(args[1]));
                } else if (args.length > 0 && args[0].equals("frost-walker")) {
                    frostWalker(out, world, player);
                } else if (args.length > 0 && args[0].equals("effects")) {
                    effects(out, world, player);
                } else if (args.length > 0 && args[0].equals("projectiles")) {
                    projectiles(out, world, player);
                } else {
                    offers(out, world, player);
                    anvil(out, player, world);
                    grindstone(out, player, world);
                    combat(out, world, player);
                }
            }
            server.close();
        } catch (Exception failure) {
            failure.printStackTrace();
            System.exit(1);
        }
        System.exit(0);
    }

    private static net.minecraft.world.item.enchantment.Enchantment decode(ServerLevel world, Path file) throws Exception {
        var ops = world.registryAccess().createSerializationContext(com.mojang.serialization.JsonOps.INSTANCE);
        var json = com.google.gson.JsonParser.parseString(java.nio.file.Files.readString(file));
        return net.minecraft.world.item.enchantment.Enchantment.DIRECT_CODEC.parse(ops, json).getOrThrow();
    }

    private static void tools(PrintWriter out, ServerLevel world, Path file) throws Exception {
        var enchantment = net.minecraft.core.Holder.direct(decode(world, file));
        var bow = new ItemStack(Items.BOW);
        bow.enchant(enchantment, 1);
        bow.setDamageValue(1);
        for (var item : new net.minecraft.world.item.Item[]{Items.ARROW, Items.SPECTRAL_ARROW}) {
            for (int count = 1; count <= 6; count++) {
                for (int damage : new int[]{-1, 0, 1}) {
                    var ammo = new ItemStack(item, count);
                    if (damage >= 0) ammo.set(DataComponents.DAMAGE, damage);
                    out.printf("ammo %s %d %d %d%n", BuiltInRegistries.ITEM.getKey(item), count, damage,
                        EnchantmentHelper.processAmmoUse(world, bow, ammo, 1));
                }
            }
        }
        for (int count = 1; count <= 2; count++) {
            for (int damage : new int[]{-1, 0, 1}) {
                var pick = new ItemStack(Items.IRON_PICKAXE, count);
                pick.enchant(enchantment, 1);
                if (damage < 0) pick.remove(DataComponents.DAMAGE);
                else pick.setDamageValue(damage);
                out.printf("pick %d %d %d %d%n", count, damage,
                    EnchantmentHelper.processDurabilityChange(world, pick, 1),
                    EnchantmentHelper.processBlockExperience(world, pick, 2));
            }
        }
    }

    private static void actions(PrintWriter out, ServerLevel world, ServerPlayer player, Path file) throws Exception {
        var enchantment = decode(world, file);
        var bow = new ItemStack(Items.BOW);
        var held = new net.minecraft.world.item.enchantment.EnchantedItemInUse(bow, EquipmentSlot.MAINHAND, player);
        for (int damage = 0; damage <= 2; damage++) {
            bow.setDamageValue(damage);
            var arrow = EntityTypes.ARROW.create(world, EntitySpawnReason.COMMAND);
            enchantment.onProjectileSpawned(world, 1, held, arrow);
            var wear = new org.apache.commons.lang3.mutable.MutableFloat(3f);
            enchantment.modifyDurabilityChange(world, 1, bow, wear);
            out.println(damage + "\t" + arrow.getRemainingFireTicks() + "\t" + wear.floatValue());
        }
    }

    private static void values(PrintWriter out, ServerLevel world, Path file) throws Exception {
        var enchantment = decode(world, file);
        var sword = new ItemStack(Items.DIAMOND_SWORD);
        var random = world.getRandom();
        for (int level = 1; level <= 3; level++) {
            for (int seed = 0; seed < 16; seed++) {
                random.setSeed(seed);
                var value = new org.apache.commons.lang3.mutable.MutableFloat(2f);
                enchantment.modifyDurabilityChange(world, level, sword, value);
                float next = random.nextFloat();
                random.setSeed(seed);
                StringBuilder draws = new StringBuilder();
                for (float draw = random.nextFloat(); draw != next; draw = random.nextFloat()) {
                    if (draws.length() == 32) throw new AssertionError("unrecognised draw sequence");
                    draws.append(draw < 0.5f ? '1' : '0');
                }
                out.println(level + "\t" + seed + "\t" + draws + "\t" + value.floatValue());
            }
        }
    }

    private static void projectiles(PrintWriter out, ServerLevel world, ServerPlayer player) throws Exception {
        var hand = net.minecraft.world.InteractionHand.MAIN_HAND;
        var off = net.minecraft.world.InteractionHand.OFF_HAND;
        world.setChunkForced(0, 0, true);
        var tasks = GameTestServer.class.getDeclaredMethod("waitUntilNextTick");
        tasks.setAccessible(true);
        var clock = net.minecraft.server.MinecraftServer.class.getDeclaredField("tickCount");
        clock.setAccessible(true);
        var poll = net.minecraft.server.MinecraftServer.class.getDeclaredMethod("pollTask");
        poll.setAccessible(true);
        long deadline = System.nanoTime() + 90_000_000_000L;
        while (!world.areEntitiesActuallyLoadedAndTicking(new net.minecraft.world.level.ChunkPos(0, 0))) {
            tasks.invoke(world.getServer());
            clock.setInt(world.getServer(), clock.getInt(world.getServer()) + 1);
            for (int i = 0; i < 256 && (boolean)poll.invoke(world.getServer()); i++) {}
            for (int i = 0; i < 64 && world.getChunkSource().pollTask(); i++) {}
            world.tick(() -> true);
            if (System.nanoTime() >= deadline) throw new IllegalStateException("Chunk never started ticking");
        }
        world.addNewPlayer(player);
        player.connection.handleAcceptPlayerLoad(new net.minecraft.network.protocol.game.ServerboundPlayerLoadedPacket());
        player.setPos(8.5, 100, 4.5);
        player.setNoGravity(true);
        player.setYRot(0);
        player.setXRot(0);
        for (int level = 0; level <= 3; level++) {
            var bow = level == 0 ? new ItemStack(Items.CROSSBOW)
                : enchanted(world, Items.CROSSBOW, Enchantments.QUICK_CHARGE, level);
            player.setItemInHand(hand, bow);
            player.setItemInHand(off, new ItemStack(Items.ARROW, 2));
            player.gameMode.useItem(player, world, bow, hand);
            for (int ticks = 1; ticks <= 40; ticks++) {
                player.doTick();
                if (!bow.get(DataComponents.CHARGED_PROJECTILES).isEmpty()) {
                    out.printf("charge %d %d %d %d%n", level, ticks, player.getItemInHand(off).getCount(), bow.getDamageValue());
                    break;
                }
            }
            player.releaseUsingItem();
            for (int ticks = 24 - level * 5; ticks <= 25 - level * 5; ticks++) {
                var trial = level == 0 ? new ItemStack(Items.CROSSBOW)
                    : enchanted(world, Items.CROSSBOW, Enchantments.QUICK_CHARGE, level);
                player.setItemInHand(hand, trial);
                player.setItemInHand(off, new ItemStack(Items.ARROW, 2));
                player.gameMode.useItem(player, world, trial, hand);
                for (int t = 0; t < ticks; t++) player.doTick();
                player.releaseUsingItem();
                out.printf("release %d %d %s%n", level, ticks, !trial.get(DataComponents.CHARGED_PROJECTILES).isEmpty());
            }
        }
        for (var ammo : java.util.List.of(Items.ARROW, Items.SPECTRAL_ARROW, Items.FIREWORK_ROCKET)) {
            for (boolean multi : new boolean[]{false, true}) {
                int n = multi ? 3 : 1;
                double[] angles = new double[n], speeds = new double[n];
                int samples = 256;
                for (int roll = 0; roll < samples; roll++) {
                    var bow = multi ? enchanted(world, Items.CROSSBOW, Enchantments.MULTISHOT, 1) : new ItemStack(Items.CROSSBOW);
                    player.setItemInHand(hand, bow);
                    player.setItemInHand(off, new ItemStack(ammo, 4));
                    player.gameMode.useItem(player, world, bow, hand);
                    for (int t = 0; t < 26; t++) player.doTick();
                    player.releaseUsingItem();
                    player.gameMode.useItem(player, world, bow, hand);
                    var shots = world.getEntities(player, player.getBoundingBox().inflate(2));
                    if (shots.size() != n) throw new IllegalStateException("Found " + shots.size() + " shots for " + bow);
                    if (roll == 0) out.printf("wear %s %d %d %d%n", BuiltInRegistries.ITEM.getKey(ammo).getPath(),
                        n, bow.getDamageValue(), player.getItemInHand(off).getCount());
                    for (int i = 0; i < n; i++) {
                        var shot = shots.get(i);
                        var v = shot.getDeltaMovement();
                        angles[i] += Math.toDegrees(Math.atan2(v.x, v.z));
                        speeds[i] += v.length();
                        shot.discard();
                    }
                }
                for (int i = 0; i < n; i++) out.printf("spread %s %d %d %s %s%n",
                    BuiltInRegistries.ITEM.getKey(ammo).getPath(), n, i, angles[i] / samples, speeds[i] / samples);
            }
        }
    }

    private static void frostWalker(PrintWriter out, ServerLevel world, ServerPlayer player) {
        world.getChunk(0, 0);
        var centre = new BlockPos(6, 80, 6);
        var level = net.minecraft.world.level.block.state.properties.BlockStateProperties.LEVEL;
        var waterlogged = net.minecraft.world.level.block.state.properties.BlockStateProperties.WATERLOGGED;
        world.setBlockAndUpdate(centre, Blocks.STONE.defaultBlockState());
        var source = centre.north();
        var flowing = centre.south();
        var grate = centre.east();
        var covered = centre.west();
        var occupied = covered.north();
        world.setBlockAndUpdate(source, Blocks.WATER.defaultBlockState());
        world.setBlockAndUpdate(flowing, Blocks.WATER.defaultBlockState().setValue(level, 1));
        var copperGrate = BuiltInRegistries.BLOCK.getValue(net.minecraft.resources.Identifier.parse("minecraft:copper_grate"));
        world.setBlockAndUpdate(grate, copperGrate.defaultBlockState().setValue(waterlogged, true));
        world.setBlockAndUpdate(covered, Blocks.WATER.defaultBlockState());
        world.setBlockAndUpdate(covered.above(), Blocks.STONE.defaultBlockState());
        world.setBlockAndUpdate(occupied, Blocks.WATER.defaultBlockState());
        var pig = EntityTypes.PIG.create(world, EntitySpawnReason.COMMAND);
        pig.setPos(5.5, 80, 5.5);
        world.addFreshEntity(pig);
        player.setPos(6.5, 81, 6.5);
        player.setOnGround(true);
        player.setItemSlot(EquipmentSlot.FEET, enchanted(world, Items.IRON_BOOTS, Enchantments.FROST_WALKER, 1));
        EnchantmentHelper.runLocationChangedEffects(world, player);
        for (var position : new BlockPos[] {source, flowing, grate, covered, occupied}) {
            out.printf("frost-walker\t%s\t%s%n", position, world.getBlockState(position));
        }
    }

    private static float exhaustion(ServerPlayer player) {
        var output = TagValueOutput.createWithContext(ProblemReporter.DISCARDING, player.registryAccess());
        player.getFoodData().addAdditionalSaveData(output);
        return output.buildResult().getFloatOr("foodExhaustionLevel", 0);
    }

    private static void effects(PrintWriter out, ServerLevel world, ServerPlayer player) {
        var pig = EntityTypes.PIG.create(world, EntitySpawnReason.COMMAND);
        var attack = world.damageSources().playerAttack(player);
        var arrow = new ItemStack(Items.ARROW);
        for (int n = 1; n <= 3; n++) {
            var rod = enchanted(world, Items.FISHING_ROD, Enchantments.LURE, n);
            rod.enchant(world.registryAccess().lookupOrThrow(Registries.ENCHANTMENT).getOrThrow(Enchantments.LUCK_OF_THE_SEA), n);
            var spin = enchanted(world, Items.TRIDENT, Enchantments.RIPTIDE, n);
            var loyalty = enchanted(world, Items.TRIDENT, Enchantments.LOYALTY, n);
            var bow = enchanted(world, Items.CROSSBOW, Enchantments.QUICK_CHARGE, n);
            var sounds = EnchantmentHelper.pickHighestLevel(bow, EnchantmentEffectComponents.CROSSBOW_CHARGING_SOUNDS).orElseThrow();
            var tridentSound = EnchantmentHelper.pickHighestLevel(spin, EnchantmentEffectComponents.TRIDENT_SOUND).orElseThrow();
            out.printf("gear\t%d\t%s\t%d\t%d\t%s\t%s\t%s\t%s\t%s\t%d%n", n,
                EnchantmentHelper.getFishingTimeReduction(world, rod, player),
                EnchantmentHelper.getFishingLuckBonus(world, rod, player),
                EnchantmentHelper.getTridentReturnToOwnerAcceleration(world, loyalty, player),
                EnchantmentHelper.getTridentSpinAttackStrength(spin, player),
                tridentSound.unwrapKey().orElseThrow().identifier(),
                sounds.start().orElseThrow().unwrapKey().orElseThrow().identifier(), sounds.mid().isPresent(),
                sounds.end().orElseThrow().unwrapKey().orElseThrow().identifier(),
                EnchantmentHelper.getPiercingCount(world, enchanted(world, Items.CROSSBOW, Enchantments.PIERCING, n), arrow));
            var mace = enchanted(world, Items.MACE, Enchantments.BREACH, n);
            var density = enchanted(world, Items.MACE, Enchantments.DENSITY, n);
            var sword = enchanted(world, Items.IRON_SWORD, Enchantments.SWEEPING_EDGE, n);
            for (var slot : new EquipmentSlot[]{EquipmentSlot.MAINHAND, EquipmentSlot.OFFHAND}) {
                double[] ratio = {0};
                EnchantmentHelper.forEachModifier(sword, slot, (attr, mod) -> ratio[0] += mod.amount());
                out.printf("melee\t%d\t%s\t%s\t%s\t%s%n", n, slot.getName(), ratio[0],
                    EnchantmentHelper.modifyArmorEffectiveness(world, mace, pig, attack, 0.8f),
                    EnchantmentHelper.modifyFallBasedDamage(world, density, pig, attack, 0f));
            }
            for (int food : new int[]{6, 7}) {
                var spear = enchanted(world, Items.IRON_SPEAR, Enchantments.LUNGE, n);
                player.setItemSlot(EquipmentSlot.MAINHAND, spear);
                player.getFoodData().setFoodLevel(food);
                player.setDeltaMovement(0, 0, 0);
                player.setYRot(0);
                player.setXRot(30);
                float before = exhaustion(player);
                EnchantmentHelper.doPostPiercingAttackEffects(world, player);
                out.printf("lunge\t%d\t%d\t%d\t%s\t%s%n", n, food, spear.getDamageValue(),
                    exhaustion(player) - before, player.getDeltaMovement().z);
            }
        }
        var boots = enchanted(world, Items.IRON_BOOTS, Enchantments.SOUL_SPEED, 3);
        player.setItemSlot(EquipmentSlot.MAINHAND, ItemStack.EMPTY);
        player.setItemSlot(EquipmentSlot.FEET, boots);
        var floor = new BlockPos(8, 99, 4);
        for (var block : new net.minecraft.world.level.block.Block[]{Blocks.STONE, Blocks.SOUL_SAND, Blocks.AIR, Blocks.STONE, Blocks.SOUL_SOIL}) {
            world.setBlockAndUpdate(floor, block.defaultBlockState());
            player.setPos(8.5, 100, 4.5);
            player.setOnGround(block != Blocks.AIR);
            EnchantmentHelper.runLocationChangedEffects(world, player);
            out.printf("step\t%s\t%s\t%s\t%s\t%s%n", BuiltInRegistries.BLOCK.getKey(block),
                player.getAttributeValue(Attributes.MOVEMENT_SPEED), player.getAttributeValue(Attributes.MOVEMENT_EFFICIENCY),
                player.getAttribute(Attributes.MOVEMENT_SPEED).getModifiers().stream().map(m -> m.id().toString()).findFirst().orElse("-"),
                player.getAttribute(Attributes.MOVEMENT_EFFICIENCY).getModifiers().stream().map(m -> m.id().toString()).findFirst().orElse("-"));
        }
        var still = EntityTypes.PIG.create(world, EntitySpawnReason.COMMAND);
        still.setNoAi(true);
        still.setPos(8.5, 99.875, 4.5);
        var worn = boots.copy();
        still.setItemSlot(EquipmentSlot.FEET, worn);
        world.setBlockAndUpdate(floor, Blocks.SOUL_SAND.defaultBlockState());
        int extra = 0;
        int trials = 4000;
        for (int i = 0; i <= trials; i++) {
            int damage = (worn.getDamageValue() + 1) % 100;
            worn.setDamageValue(damage);
            still.setOnGround(true);
            still.tick();
            if (i > 0) extra += worn.getDamageValue() - damage;
        }
        out.printf("wear-roll\t%d\t%d%n", trials, extra);
        // Let any wear from the last roll settle before replacing the floor.
        int beforeWear;
        do {
            beforeWear = worn.getDamageValue();
            still.tick();
        } while (worn.getDamageValue() != beforeWear);
        world.setBlockAndUpdate(floor, Blocks.STONE.defaultBlockState());
        still.tick();
        out.printf("stationary\t%s%n", still.getAttributeValue(Attributes.MOVEMENT_EFFICIENCY));
        worn.setDamageValue(worn.getDamageValue() + 1);
        still.tick();
        out.printf("worn-still\t%s%n", still.getAttributeValue(Attributes.MOVEMENT_EFFICIENCY));
        EnchantmentHelper.stopLocationBasedEffects(player);
        pig.setPos(8.5, 100, 4.5);
        pig.setOnGround(true);
        pig.setItemSlot(EquipmentSlot.FEET, boots.copy());
        world.setBlockAndUpdate(floor, Blocks.SOUL_SAND.defaultBlockState());
        EnchantmentHelper.runLocationChangedEffects(world, pig);
        out.printf("wearer\t%s\t%s\t%d%n", pig.getAttributeValue(Attributes.MOVEMENT_EFFICIENCY),
            pig.getBbWidth(), pig.getSoundSource().ordinal());
        for (boolean equipped : new boolean[]{true, false}) {
            if (!equipped) {
                EnchantmentHelper.stopLocationBasedEffects(pig);
                pig.setItemSlot(EquipmentSlot.FEET, ItemStack.EMPTY);
            }
            pig.setPos(8.5, 99.875, 4.5);
            pig.setOnGround(true);
            pig.setDeltaMovement(0.1, -0.08, 0);
            pig.travel(net.minecraft.world.phys.Vec3.ZERO);
            out.printf("drift\t%b\t%s%n", equipped, pig.getDeltaMovement().x);
        }
        player.setItemSlot(EquipmentSlot.FEET, enchanted(world, Items.IRON_BOOTS, Enchantments.FROST_WALKER, 2));
        for (boolean riding : new boolean[]{true, false}) {
            if (riding) player.startRiding(pig, true, false);
            else player.stopRiding();
            player.setPos(8.5, 100, 4.5);
            player.setOnGround(true);
            world.setBlockAndUpdate(floor, Blocks.WATER.defaultBlockState());
            EnchantmentHelper.runLocationChangedEffects(world, player);
            out.printf("frost\t%b\t%b%n", player.isPassenger(), world.getBlockState(floor).is(Blocks.FROSTED_ICE));
        }
        player.setItemSlot(EquipmentSlot.FEET, ItemStack.EMPTY);
        for (var entry : Arrays.asList(Enchantments.AQUA_AFFINITY, Enchantments.BLAST_PROTECTION,
                Enchantments.DEPTH_STRIDER, Enchantments.EFFICIENCY, Enchantments.FIRE_PROTECTION,
                Enchantments.RESPIRATION, Enchantments.SWIFT_SNEAK)) {
            var stack = enchanted(world, Items.IRON_BOOTS, entry, 2);
            for (var slot : new EquipmentSlot[]{EquipmentSlot.MAINHAND, EquipmentSlot.HEAD,
                    EquipmentSlot.CHEST, EquipmentSlot.LEGS, EquipmentSlot.FEET}) {
                EnchantmentHelper.forEachModifier(stack, slot, (attribute, modifier) ->
                    out.printf("attribute\t%s\t%s\t%s\t%s\t%s\t%d%n", entry.identifier(), slot.getName(),
                        attribute.unwrapKey().orElseThrow().identifier(), modifier.id(), modifier.amount(), modifier.operation().ordinal()));
            }
        }
        for (var item : Arrays.asList(Items.IRON_BOOTS, Items.IRON_SWORD)) {
            var tool = enchanted(world, item, Enchantments.UNBREAKING, 3);
            out.printf("wear\t%s\t%d%n", BuiltInRegistries.ITEM.getKey(item), EnchantmentHelper.processDurabilityChange(world, tool, 60000));
        }
        var sword = enchanted(world, Items.IRON_SWORD, Enchantments.FIRE_ASPECT, 2);
        sword.enchant(world.registryAccess().lookupOrThrow(Registries.ENCHANTMENT).getOrThrow(Enchantments.LOOTING), 3);
        player.setItemSlot(EquipmentSlot.MAINHAND, sword);
        var spider = EntityTypes.SPIDER.create(world, EntitySpawnReason.COMMAND);
        var bane = enchanted(world, Items.IRON_SWORD, Enchantments.BANE_OF_ARTHROPODS, 2);
        EnchantmentHelper.doPostAttackEffectsWithItemSource(world, spider, attack, bane);
        EnchantmentHelper.doPostAttackEffectsWithItemSource(world, pig, attack, sword);
        var flame = enchanted(world, Items.BOW, Enchantments.FLAME, 1);
        var shot = EntityTypes.ARROW.create(world, EntitySpawnReason.COMMAND);
        EnchantmentHelper.onProjectileSpawned(world, flame, shot, broken -> {});
        out.printf("hit\t%d\t%d\t%d\t%s\t%s%n", pig.getRemainingFireTicks(), shot.getRemainingFireTicks(),
            spider.getEffect(net.minecraft.world.effect.MobEffects.SLOWNESS).getAmplifier(),
            EnchantmentHelper.processEquipmentDropChance(world, pig, attack, 0f),
            EnchantmentHelper.modifyKnockback(world, enchanted(world, Items.IRON_SWORD, Enchantments.KNOCKBACK, 2), pig, attack, 0f));
        var thorns = enchanted(world, Items.IRON_CHESTPLATE, Enchantments.THORNS, 10);
        pig.setItemSlot(EquipmentSlot.CHEST, thorns);
        EnchantmentHelper.doPostAttackEffects(world, pig, attack);
        out.printf("thorns\t%d%n", thorns.getDamageValue());
        var cursed = enchanted(world, Items.IRON_BOOTS, Enchantments.BINDING_CURSE, 1);
        cursed.enchant(world.registryAccess().lookupOrThrow(Registries.ENCHANTMENT).getOrThrow(Enchantments.VANISHING_CURSE), 1);
        var infinity = enchanted(world, Items.BOW, Enchantments.INFINITY, 1);
        out.printf("items\t%s\t%s\t%d\t%d\t%d\t%d%n",
            EnchantmentHelper.has(cursed, EnchantmentEffectComponents.PREVENT_ARMOR_CHANGE),
            EnchantmentHelper.has(cursed, EnchantmentEffectComponents.PREVENT_EQUIPMENT_DROP),
            EnchantmentHelper.processAmmoUse(world, infinity, arrow, 1),
            EnchantmentHelper.processAmmoUse(world, infinity, new ItemStack(Items.SPECTRAL_ARROW), 1),
            EnchantmentHelper.processBlockExperience(world, enchanted(world, Items.IRON_PICKAXE, Enchantments.SILK_TOUCH, 1), 9),
            EnchantmentHelper.modifyDurabilityToRepairFromXp(world, enchanted(world, Items.IRON_PICKAXE, Enchantments.MENDING, 1), 9));
    }

    private static void offers(PrintWriter out, ServerLevel world, ServerPlayer player) throws Exception {
        var centre = world.getRespawnData().pos().atY(120);
        var offsets = net.minecraft.world.level.block.EnchantingTableBlock.BOOKSHELF_OFFSETS;
        var access = ContainerLevelAccess.create(world, centre);
        var seedField = Player.class.getDeclaredField("enchantmentSeed");
        seedField.setAccessible(true);
        var registry = world.registryAccess().lookupOrThrow(Registries.ENCHANTMENT);
        for (int shelves : new int[]{0, 4, 15, 22}) {
            for (int i = 0; i < offsets.size(); i++) {
                world.setBlockAndUpdate(centre.offset(offsets.get(i)), (i < shelves ? Blocks.BOOKSHELF : Blocks.AIR).defaultBlockState());
            }
            for (int seed : new int[]{1, 42, -918273, Integer.MAX_VALUE}) {
                for (var item : Arrays.asList(Items.BOOK, Items.DIAMOND_PICKAXE, Items.GOLDEN_SWORD, Items.BOW, Items.IRON_BOOTS)) {
                    for (int row = 0; row < 3; row++) {
                        seedField.setInt(player, seed);
                        player.experienceLevel = 100;
                        var menu = new EnchantmentMenu(1, player.getInventory(), access);
                        menu.getSlot(0).set(new ItemStack(item));
                        menu.getSlot(1).set(new ItemStack(Items.LAPIS_LAZULI, 3));
                        int cost = menu.costs[row];
                        int clue = menu.enchantClue[row];
                        String name = clue < 0 ? "-" : registry.get(clue).orElseThrow().key().identifier().toString();
                        int level = menu.levelClue[row];
                        menu.clickMenuButton(player, row);
                        out.printf("offer\t%d\t%d\t%s\t%d\t%d\t%s\t%d\t%s%n", seed, shelves, BuiltInRegistries.ITEM.getKey(item),
                            row, cost, name, level, list(menu.getSlot(0).getItem()));
                    }
                }
            }
        }
    }

    private static void anvil(PrintWriter out, ServerPlayer player, ServerLevel world) {
        var materials = new ItemStack(Items.IRON_INGOT, 3);
        var worn = new ItemStack(Items.IRON_PICKAXE);
        worn.setDamageValue(200);
        anvilCase(out, player, "material", worn, materials, "");
        anvilCase(out, player, "material_rename", worn, materials, "Probe Pick");
        var same = new ItemStack(Items.IRON_PICKAXE);
        same.setDamageValue(220);
        anvilCase(out, player, "combine", worn, same, "");
        var first = enchanted(world, Items.ENCHANTED_BOOK, Enchantments.EFFICIENCY, 2);
        var second = enchanted(world, Items.ENCHANTED_BOOK, Enchantments.EFFICIENCY, 2);
        anvilCase(out, player, "books", first, second, "");
        anvilCase(out, player, "apply_book", worn, first, "");
        var silk = enchanted(world, Items.IRON_PICKAXE, Enchantments.SILK_TOUCH, 1);
        var fortune = enchanted(world, Items.ENCHANTED_BOOK, Enchantments.FORTUNE, 3);
        anvilCase(out, player, "incompatible", silk, fortune, "");
        worn.set(DataComponents.REPAIR_COST, 39);
        anvilCase(out, player, "only_rename", worn, ItemStack.EMPTY, "Probe Pick");
        anvilCase(out, player, "too_expensive", worn, materials, "");
    }

    private static void anvilCase(PrintWriter out, ServerPlayer player, String name, ItemStack first, ItemStack second, String rename) {
        var menu = new AnvilMenu(2, player.getInventory(), ContainerLevelAccess.NULL);
        menu.getSlot(0).set(first.copy());
        menu.getSlot(1).set(second.copy());
        menu.setItemName(rename);
        var result = menu.getSlot(2).getItem();
        out.printf("anvil\t%s\t%d\t%s\t%d\t%d\t%s\t%s%n", name, menu.getCost(),
            result.isEmpty() ? "-" : BuiltInRegistries.ITEM.getKey(result.getItem()), result.getDamageValue(),
            result.getOrDefault(DataComponents.REPAIR_COST, 0), list(result), result.has(DataComponents.CUSTOM_NAME));
    }

    private static void grindstone(PrintWriter out, ServerPlayer player, ServerLevel world) throws Exception {
        var cursed = enchanted(world, Items.IRON_PICKAXE, Enchantments.EFFICIENCY, 4);
        cursed.enchant(world.registryAccess().lookupOrThrow(Registries.ENCHANTMENT).getOrThrow(Enchantments.VANISHING_CURSE), 1);
        cursed.setDamageValue(100);
        grindstoneCase(out, player, "curse", cursed, ItemStack.EMPTY);
        grindstoneCase(out, player, "book", enchanted(world, Items.ENCHANTED_BOOK, Enchantments.EFFICIENCY, 4), ItemStack.EMPTY);
        var first = new ItemStack(Items.IRON_PICKAXE);
        var second = new ItemStack(Items.IRON_PICKAXE);
        first.setDamageValue(200);
        second.setDamageValue(220);
        grindstoneCase(out, player, "combine", first, second);
    }

    private static void grindstoneCase(PrintWriter out, ServerPlayer player, String name, ItemStack first, ItemStack second)
            throws Exception {
        var menu = new GrindstoneMenu(3, player.getInventory(), ContainerLevelAccess.NULL);
        menu.getSlot(0).set(first);
        menu.getSlot(1).set(second);
        var resultSlot = menu.getSlot(2);
        var result = resultSlot.getItem();
        var xp = resultSlot.getClass().getDeclaredMethod("getExperienceFromItem", ItemStack.class);
        xp.setAccessible(true);
        int value = (Integer) xp.invoke(resultSlot, first) + (Integer) xp.invoke(resultSlot, second);
        out.printf("grindstone\t%s\t%s\t%d\t%d\t%s\t%d%n", name,
            result.isEmpty() ? "-" : BuiltInRegistries.ITEM.getKey(result.getItem()), result.getDamageValue(),
            result.getOrDefault(DataComponents.REPAIR_COST, 0), list(result), value);
    }

    private static void combat(PrintWriter out, ServerLevel world, ServerPlayer player) {
        var pig = EntityTypes.PIG.create(world, EntitySpawnReason.COMMAND);
        var zombie = EntityTypes.ZOMBIE.create(world, EntitySpawnReason.COMMAND);
        for (var enchant : Arrays.asList(Enchantments.SHARPNESS, Enchantments.SMITE, Enchantments.BANE_OF_ARTHROPODS)) {
            for (var victim : Arrays.asList(pig, zombie)) {
                var sword = enchanted(world, Items.IRON_SWORD, enchant, 3);
                var source = world.damageSources().playerAttack(player);
                float damage = EnchantmentHelper.modifyDamage(world, sword, victim, source, 6.0f);
                out.printf("attack\t%s\t%s\t%.6f%n", enchant.identifier(), BuiltInRegistries.ENTITY_TYPE.getKey(victim.getType()), damage);
            }
        }
        for (var enchant : Arrays.asList(Enchantments.PROTECTION, Enchantments.FEATHER_FALLING, Enchantments.FIRE_PROTECTION,
                Enchantments.BLAST_PROTECTION, Enchantments.PROJECTILE_PROTECTION)) {
            var boots = enchanted(world, Items.DIAMOND_BOOTS, enchant, 4);
            zombie.setItemSlot(EquipmentSlot.FEET, boots);
            for (var source : Arrays.asList(world.damageSources().fall(), world.damageSources().onFire(),
                    world.damageSources().arrow(null, player), world.damageSources().explosion(null, null), world.damageSources().playerAttack(player))) {
                float protection = EnchantmentHelper.getDamageProtection(world, zombie, source);
                float damage = source.is(net.minecraft.tags.DamageTypeTags.BYPASSES_ARMOR) ? 10.0f
                    : CombatRules.getDamageAfterAbsorb(zombie, 10.0f, source, 5.0f, 2.0f);
                out.printf("armour\t%s\t%s\t%.6f\t%.6f%n", enchant.identifier(),
                    source.typeHolder().unwrapKey().orElseThrow().identifier(), protection, CombatRules.getDamageAfterMagicAbsorb(damage, protection));
            }
        }
    }

    private static ItemStack enchanted(ServerLevel world, net.minecraft.world.item.Item item,
            ResourceKey<net.minecraft.world.item.enchantment.Enchantment> enchant, int level) {
        var stack = new ItemStack(item);
        stack.enchant(world.registryAccess().lookupOrThrow(Registries.ENCHANTMENT).getOrThrow(enchant), level);
        return stack;
    }

    private static String list(ItemStack stack) {
        return EnchantmentHelper.getEnchantmentsForCrafting(stack).entrySet().stream()
            .map(entry -> entry.getKey().unwrapKey().orElseThrow().identifier() + "=" + entry.getIntValue())
            .sorted().collect(Collectors.joining(","));
    }
}
