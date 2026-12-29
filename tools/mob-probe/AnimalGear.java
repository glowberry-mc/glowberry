import java.util.*;
import net.minecraft.core.*;
import net.minecraft.core.registries.BuiltInRegistries;
import net.minecraft.network.protocol.game.*;
import net.minecraft.server.level.*;
import net.minecraft.util.ProblemReporter;
import net.minecraft.world.InteractionHand;
import net.minecraft.world.entity.*;
import net.minecraft.world.entity.animal.equine.*;
import net.minecraft.world.entity.item.ItemEntity;
import net.minecraft.world.item.*;
import net.minecraft.world.level.block.Blocks;
import net.minecraft.world.level.gameevent.*;
import net.minecraft.world.level.storage.TagValueOutput;
import net.minecraft.world.phys.Vec3;

/** One pulse or one click per fresh animal. Keep packet and save evidence alongside the outcome. */
final class AnimalGear extends MobProbe.CombatClient implements GameEventListener {
    static final BlockPos BOX = new BlockPos(8, 80, 9);
    static final InteractionHand HAND = InteractionHand.MAIN_HAND;
    ServerLevel world;
    ServerPlayer player;
    Mob subject;

    public PositionSource getListenerSource() { return new BlockPositionSource(BOX); }
    public int getListenerRadius() { return 8; }
    public boolean handleGameEvent(ServerLevel level, Holder<GameEvent> event, GameEvent.Context context, Vec3 pos) {
        events.add(event.unwrapKey().orElseThrow().identifier().getPath() + "@" +
            (context.sourceEntity() == subject ? "animal" : context.sourceEntity() == player ? "player" : "other"));
        return false;
    }
    @Override public void send(net.minecraft.network.protocol.Packet<?> packet,
            io.netty.channel.ChannelFutureListener listener, boolean flush) {
        if (subject == null) return;
        switch (packet) {
            case ClientboundBundlePacket p -> p.subPackets().forEach(this::send);
            case ClientboundSoundPacket p -> events.add(p.getSound().value().location().getPath() + ":" + p.getSource());
            case ClientboundLevelEventPacket p -> events.add("level:" + p.getType());
            case ClientboundSetEquipmentPacket p when p.getEntity() == subject.getId() -> events.add("equipment:" + p.getSlots());
            case ClientboundSetEntityDataPacket p when p.id() == subject.getId() -> {
                for (var f : p.packedItems()) events.add("data:" + f.id() + "=" + f.value());
            }
            case ClientboundUpdateAdvancementsPacket p -> events.add("progress:" + p.progress().keySet());
            default -> {}
        }
    }

    static void run(ServerLevel level) throws Exception {
        var probe = new AnimalGear();
        probe.world = level;
        MobProbe.forceArea(level, 0);
        MobProbe.cmd(level, "time set midnight");
        MobProbe.cmd(level, "fill 3 79 3 13 79 13 stone");
        probe.player = probe.join(level, "Keeper");
        probe.player.setPos(8.5, 80, 5.5);
        level.getChunkSource().move(probe.player);
        for (int i = 0; i < 12; i++) {
            level.tick(() -> true);
            probe.player.connection.chunkSender.sendNextChunks(probe.player);
            probe.player.connection.chunkSender.onChunkBatchReceivedByClient(64);
        }
        level.getChunk(BOX).getListenerRegistry(5).register(probe);
        level.setBlockAndUpdate(BOX, Blocks.DISPENSER.defaultBlockState());
        for (String kind : List.of("horse", "zombie_horse", "skeleton_horse", "donkey", "mule", "llama",
                "trader_llama", "camel", "camel_husk", "wolf", "happy_ghast", "nautilus", "zombie_nautilus", "pig", "strider")) {
            var items = new ArrayList<Item>();
            if (List.of("donkey", "mule", "llama", "trader_llama").contains(kind)) items.add(Items.CHEST);
            if (!kind.endsWith("llama") && !kind.equals("wolf") && !kind.equals("happy_ghast")) items.add(Items.SADDLE);
            for (var item : BuiltInRegistries.ITEM) {
                var name = BuiltInRegistries.ITEM.getKey(item).getPath();
                if (kind.endsWith("horse") && name.endsWith("_horse_armor")
                    || kind.endsWith("nautilus") && name.endsWith("_nautilus_armor")
                    || kind.endsWith("llama") && name.endsWith("_carpet") && !name.contains("moss")
                    || kind.equals("happy_ghast") && name.endsWith("_harness")
                    || kind.equals("wolf") && item == Items.WOLF_ARMOR) items.add(item);
            }
            for (var item : items) {
                for (int flags = 0; flags < 16; flags++) {
                    if ((flags & 1) != 0 && List.of("happy_ghast", "strider", "pig", "camel", "camel_husk").contains(kind)) continue;
                    for (boolean hand : List.of(false, true)) probe.scene(kind, item, flags, hand);
                }
            }
        }
        for (int flags : List.of(17, 21, 33)) probe.scene("donkey", Items.CHEST, flags, false);
        for (int flags : List.of(17, 21, 33)) probe.scene("horse", Items.SADDLE, flags, false);
        level.getServer().getPlayerList().remove(probe.player);
    }

    Mob animal(String kind, boolean tame, boolean baby) {
        var type = BuiltInRegistries.ENTITY_TYPE.getValue(net.minecraft.resources.Identifier.withDefaultNamespace(kind));
        var mob = (Mob)type.create(world, EntitySpawnReason.COMMAND);
        mob.setNoAi(true);
        MobProbe.placeMob(world, mob, 8.5, 80, 8.5);
        if (tame && mob instanceof AbstractHorse horse) horse.tameWithName(player);
        if (tame && mob instanceof TamableAnimal pet) {
            mob.getRandom().setSeed(42);
            for (int i = 0; i < 64 && !pet.isTame(); i++) {
                player.setItemInHand(HAND, new ItemStack(kind.equals("wolf") ? Items.BONE : Items.PUFFERFISH));
                player.interactOn(mob, HAND, Vec3.ZERO);
            }
            if (!pet.isTame()) throw new AssertionError(kind);
        }
        if (baby) mob.setBaby(true);
        return mob;
    }

    static void clicks(ServerLevel level) throws Exception {
        var probe = new AnimalGear();
        probe.world = level;
        MobProbe.forceArea(level, 0);
        MobProbe.cmd(level, "time set midnight");
        MobProbe.cmd(level, "fill 3 79 3 13 79 13 stone");
        probe.player = probe.join(level, "Keeper");
        var rider = new MobProbe.CombatClient().join(level, "Rider");
        for (String kind : List.of("horse", "donkey", "llama", "camel", "camel_husk")) {
            for (String item : List.of("saddle", "diamond_horse_armor", "red_carpet", "red_harness", "wolf_armor", "chest")) {
                for (int flags = 0; flags < 16; flags++) {
                    if ((flags & 8) != 0 && kind.equals("llama")) continue;
                    probe.click(kind, item, flags, rider);
                }
            }
        }
        for (String kind : List.of("nautilus", "camel", "horse")) {
            for (String item : List.of("stick[equippable={slot:saddle,equip_on_interact:false}]",
                    "stick[equippable={slot:saddle,equip_on_interact:true,allowed_entities:pig}]",
                    "stick[equippable={slot:saddle,equip_on_interact:true}]")) {
                for (int flags : List.of(16, 17)) probe.click(kind, item, flags, rider);
            }
        }
        level.getServer().getPlayerList().remove(rider);
        level.getServer().getPlayerList().remove(probe.player);
    }

    void click(String kind, String item, int flags, ServerPlayer rider) {
        player.setPos(8.5, 80, 6.5);
        rider.setPos(8.5, 80, 10.5);
        subject = animal(kind, true, false);
        var hand = (flags & 1) == 0 ? HAND : InteractionHand.OFF_HAND;
        if ((flags & 8) != 0) subject.setItemSlot(EquipmentSlot.SADDLE, new ItemStack(Items.SADDLE));
        if ((flags & 16) == 0 && !((flags & 4) == 0 ? rider : player).startRiding(subject, true, true))
            throw new AssertionError(kind);
        MobProbe.tickN(world, 2);
        player.setItemInHand(HAND, ItemStack.EMPTY);
        player.setItemInHand(InteractionHand.OFF_HAND, ItemStack.EMPTY);
        String slot = hand == HAND ? "mainhand" : "offhand";
        MobProbe.cmd(world, "item replace entity Keeper weapon." + slot + " with " + item);
        if (player.getItemInHand(hand).isEmpty()) throw new AssertionError(item);
        player.setShiftKeyDown((flags & 2) != 0);
        player.interactOn(subject, hand, Vec3.ZERO);
        MobProbe.dump.printf("%s %s %d %b %b %d %b %b %b%n", kind, item, flags,
            player.getVehicle() == subject, player.containerMenu != player.inventoryMenu,
            player.getItemInHand(hand).getCount(), !subject.getItemBySlot(EquipmentSlot.SADDLE).isEmpty(),
            !subject.getItemBySlot(EquipmentSlot.BODY).isEmpty(), subject instanceof AbstractChestedHorse pack && pack.hasChest());
        if (player.containerMenu != player.inventoryMenu) player.closeContainer();
        player.setShiftKeyDown(false);
        player.stopRiding();
        rider.stopRiding();
        subject.discard();
    }

    int loose(Item item) {
        int count = 0;
        for (var drop : world.getEntitiesOfClass(ItemEntity.class, subject.getBoundingBox().inflate(5))) {
            if (drop.getItem().is(item)) count += drop.getItem().getCount();
            drop.discard();
        }
        return count;
    }

    void scene(String kind, Item item, int flags, boolean hand) {
        player.setPos(8.5, 80, 5.5);
        subject = animal(kind, (flags & 1) != 0, (flags & 2) != 0);
        var slot = item == Items.SADDLE ? EquipmentSlot.SADDLE : EquipmentSlot.BODY;
        if ((flags & 4) != 0) {
            if (item == Items.CHEST) ((AbstractChestedHorse)subject).setChest(true);
            else subject.setItemSlot(slot, new ItemStack(item));
        }
        if ((flags & 8) != 0) player.startRiding(subject, true, true);
        var second = (flags & 16) != 0 ? animal(kind, true, false) : null;
        if ((flags & 32) != 0) player.setPos(8.5, 80, 8.5);
        MobProbe.tickN(world, 2);
        var stack = new ItemStack(item, Math.min(2, item.getDefaultMaxStackSize()));
        var box = (net.minecraft.world.Container)world.getBlockEntity(BOX);
        events.clear();
        if (hand) {
            player.setItemInHand(HAND, stack);
            player.interactOn(subject, HAND, Vec3.ZERO);
        } else {
            box.setItem(0, stack);
            world.getBlockState(BOX).tick(world, BOX, world.getRandom());
        }
        MobProbe.tickN(world, 2);
        player.getAdvancements().flushDirty(player, false);
        var out = TagValueOutput.createWithContext(ProblemReporter.DISCARDING, world.registryAccess());
        subject.saveWithoutId(out);
        var tag = out.buildResult();
        var trace = events.toString();
        int left = (hand ? player.getItemInHand(HAND) : box.getItem(0)).getCount();
        int dropped = loose(item);
        boolean next = second != null && (item == Items.CHEST ? ((AbstractChestedHorse)second).hasChest() : !second.getItemBySlot(slot).isEmpty());
        boolean fitted = item == Items.CHEST ? tag.getBooleanOr("ChestedHorse", false) : subject.getItemBySlot(slot).is(item);
        boolean baby = subject.isBaby();
        player.stopRiding();
        subject.kill(world);
        MobProbe.dump.printf("%s %s %d %s %b %d %d %b %b %d | %s | %s %s %s%n", kind,
            BuiltInRegistries.ITEM.getKey(item).getPath(), flags, hand ? "hand" : "box", baby, left, dropped,
            fitted, next, loose(item), trace, tag.get("equipment"), tag.get("ChestedHorse"), tag.get("drop_chances"));
        subject.discard();
        if (second != null) second.discard();
        player.setItemInHand(HAND, ItemStack.EMPTY);
        box.clearContent();
    }
}
