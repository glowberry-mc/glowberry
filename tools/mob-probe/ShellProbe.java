import java.util.List;
import net.minecraft.core.Holder;
import net.minecraft.world.level.gameevent.*;
import net.minecraft.core.BlockPos;
import net.minecraft.nbt.CompoundTag;
import net.minecraft.network.protocol.Packet;
import net.minecraft.network.protocol.game.ClientGamePacketListener;
import net.minecraft.server.level.ServerEntity;
import net.minecraft.server.level.ServerLevel;
import net.minecraft.server.level.ServerPlayer;
import net.minecraft.util.ProblemReporter;
import net.minecraft.world.Difficulty;
import net.minecraft.world.InteractionHand;
import net.minecraft.world.entity.*;
import net.minecraft.world.entity.item.ItemEntity;
import net.minecraft.world.item.ItemStack;
import net.minecraft.world.item.Items;
import net.minecraft.world.level.GameType;
import net.minecraft.world.level.gamerules.GameRules;
import net.minecraft.world.level.levelgen.feature.EndPlatformFeature;
import net.minecraft.world.level.storage.TagValueOutput;
import net.minecraft.world.phys.Vec3;

/** A shelf, a firing lane and a player holding a bottle. */
final class ShellProbe {
    static ServerLevel level;
    static ServerPlayer player;
    static MobProbe.CombatClient wire = new MobProbe.CombatClient() {
        @Override public void send(Packet<?> packet, io.netty.channel.ChannelFutureListener listener, boolean flush) {
            if (packet instanceof net.minecraft.network.protocol.game.ClientboundSoundPacket p)
                events.add(p.getSound().value().location().getPath() + ":" + p.getSource());
            else super.send(packet, listener, flush);
        }
    };

    static class Viewer implements ServerEntity.Synchronizer {
        int tick;
        public void sendToTrackingPlayers(Packet<? super ClientGamePacketListener> packet) {
            row("track", tick, packet.getClass().getSimpleName());
        }
        public void sendToTrackingPlayersAndSelf(Packet<? super ClientGamePacketListener> packet) {
            sendToTrackingPlayers(packet);
        }
        public void sendToTrackingPlayersFiltered(Packet<? super ClientGamePacketListener> packet,
                                                   java.util.function.Predicate<ServerPlayer> filter) {
            sendToTrackingPlayers(packet);
        }
    }

    static void cmd(String text) {
        var server = level.getServer();
        server.getCommands().performPrefixedCommand(server.createCommandSourceStack().withSuppressedOutput(), text);
    }

    static void row(Object... fields) {
        MobProbe.dump.println(String.join(" ", java.util.Arrays.stream(fields).map(String::valueOf).toList()));
        MobProbe.dump.flush();
    }

    static CompoundTag tag(Entity e) {
        var out = TagValueOutput.createWithContext(ProblemReporter.DISCARDING, level.registryAccess());
        e.saveWithoutId(out);
        return out.buildResult();
    }

    static List<Entity> find(EntityType<?> kind) {
        return level.getEntities((Entity)null, MobProbe.PLOT, e -> e.getType() == kind);
    }

    static void clear() {
        for (var e : level.getEntities((Entity)null, MobProbe.PLOT, e -> e != player)) e.discard();
        level.tick(() -> true);
        wire.drain();
    }

    static Mob shell(String data) {
        cmd("summon shulker 4.2 100.2 4.7 " + data);
        var mob = (Mob)find(EntityTypes.SHULKER).getFirst();
        mob.getRandom().setSeed(17);
        return mob;
    }

    record Ear(BlockPos at) implements GameEventListener {
        @Override public PositionSource getListenerSource() { return new BlockPositionSource(at); }
        @Override public int getListenerRadius() { return 12; }
        @Override public boolean handleGameEvent(ServerLevel world, Holder<GameEvent> event, GameEvent.Context context, Vec3 pos) {
            row("heard", event.unwrapKey().orElseThrow().identifier().getPath(), pos);
            return false;
        }
    }

    static void saves() throws Exception {
        for (String data : List.of("{Motion:[0.4d,0.7d,0.8d]}", "{NoAI:1b,Motion:[0.4d,0.7d,0.8d]}")) {
            clear();
            var mob = shell(data);
            row("motion", data, tag(mob).get("Motion"));
            mob.tick();
            row("motionTick", data, tag(mob).get("Motion"));
        }
        clear();
        for (var type : List.of(EntityTypes.SHULKER, EntityTypes.SHULKER_BULLET, EntityTypes.PIG)) {
            var extreme = type.create(level, EntitySpawnReason.LOAD);
            var nbt = net.minecraft.nbt.TagParser.parseCompoundFully("{Pos:[4.5d,1.0E20d,4.5d],Motion:[0.4d,0.7d,0.8d]}");
            extreme.load(net.minecraft.world.level.storage.TagValueInput.create(ProblemReporter.DISCARDING, level.registryAccess(), nbt));
            row("loaded", type, tag(extreme).get("Pos"), tag(extreme).get("Motion"));
        }
        var changing = shell("{}");
        int last = -1;
        for (int i = 0; i < 1200; i++) {
            changing.tick();
            int peek = tag(changing).getByteOr("Peek", (byte)0);
            if (peek == last) continue;
            last = peek;
            row("armour", peek, changing.getArmorValue(), tag(changing).get("attributes"));
            var loaded = EntityTypes.SHULKER.create(level, EntitySpawnReason.LOAD);
            loaded.load(net.minecraft.world.level.storage.TagValueInput.create(ProblemReporter.DISCARDING, level.registryAccess(), tag(changing)));
            row("reload", peek, loaded.getArmorValue(), tag(loaded).get("attributes"));
            if (changing.getArmorValue() == 20) break;
        }
    }

    static void impacts() {
        clear();
        cmd("summon pig 12 100 4 {NoAI:1b,UUID:[I;0,0,0,80]}");
        cmd("summon shulker_bullet 4.5 100.5 4.5 {Target:[I;0,0,0,80],Steps:0,Dir:5b,TXD:0.15d}");
        var zero = find(EntityTypes.SHULKER_BULLET).getFirst();
        zero.tick();
        row("zero", tag(zero).get("Steps"), tag(zero).get("Dir"), zero.position());
        for (String kind : List.of("trident", "loyalty", "snowball", "ice_ball", "egg", "ender_pearl", "experience_bottle",
                "splash_potion", "lingering_potion", "wind_charge", "llama_spit", "firework_rocket",
                "small_fireball", "fireball", "dragon_fireball", "wither_skull", "shulker_bullet")) {
            clear();
            cmd("summon shulker_bullet 5 101 5 {NoGravity:1b}");
            player.setPos(12.5, 100, 4.5);
            var target = find(EntityTypes.SHULKER_BULLET).getFirst();
            String type = kind.equals("loyalty") ? "trident" : kind;
            String item = type.equals("trident") ? ",item:{id:'minecraft:trident',count:1" +
                (kind.equals("loyalty") ? ",components:{'minecraft:enchantments':{'minecraft:loyalty':3}}" : "") + "}" : "";
            String owner = java.util.Arrays.toString(net.minecraft.core.UUIDUtil.uuidToIntArray(player.getUUID())).replace("[", "[I;");
            cmd("summon " + type + " 4 101.15 5 {Owner:" + owner + ",Motion:[1.0d,0.0d,0.0d]" + item + "}");
            var thrown = level.getEntities((Entity)null, MobProbe.PLOT, e -> e != player && e != target).getFirst();
            thrown.tick();
            row("impact", kind, target.isRemoved(), thrown.isRemoved(), thrown.position(), thrown.getDeltaMovement(),
                tag(thrown).get("DealtDamage"), wire.drain());
            if (type.equals("trident")) {
                thrown.tick();
                row("return", kind, thrown.position(), thrown.getDeltaMovement(), tag(thrown).get("item"), wire.drain());
            }
        }
    }

    static void pushes() {
        cmd("fill -6 99 -6 15 99 15 stone");
        player.setGameMode(GameType.SURVIVAL);
        for (String kind : List.of("pig", "ghost", "shulker_bullet", "area_effect_cloud", "experience_orb",
                "vex", "arrow", "snowball", "item", "player",
                "dead", "boat", "shared", "passenger")) {
            clear();
            var lid = shell("{Peek:100b,NoAI:1b}");
            Entity body;
            if (List.of("boat", "shared", "passenger").contains(kind)) {
                cmd("summon oak_boat 4.5 100 4.5");
                var boat = find(EntityTypes.OAK_BOAT).getFirst();
                if (!kind.equals("boat")) lid.startRiding(boat, true, false);
                if (kind.equals("passenger")) {
                    cmd("summon pig 4.5 101 4.5 {NoAI:1b}");
                    body = find(EntityTypes.PIG).getFirst();
                } else body = player;
                body.startRiding(boat, true, false);
            } else if (kind.equals("player") || kind.equals("dead")) {
                body = player;
                if (kind.equals("dead")) player.setHealth(0);
            } else {
                String type = kind.equals("ghost") ? "pig" : kind;
                cmd("summon " + type + " 4.5 101 4.5 " + (kind.equals("item") ? "{Item:{id:apple,count:1}}" : "{}"));
                body = level.getEntities((Entity)null, MobProbe.PLOT, e -> e != player && e != lid).getFirst();
                if (kind.equals("ghost")) body.noPhysics = true;
            }
            body.setPos(4.5, 101, 4.5);
            for (int i = 0; i < 20; i++) lid.tick();
            row("push", kind, body.getY(), body.isAlive(), body.isPassenger(), body.noPhysics, lid.getY(), lid.getBoundingBox());
            player.stopRiding();
            player.setHealth(20);
            player.setPos(12.5, 100, 4.5);
        }
        player.setGameMode(GameType.CREATIVE);
    }

    static void copyLimit() {
        for (int height : List.of(108, 109, 110)) {
            int moved = 0, copies = 0;
            for (int seed = 0; seed < 64; seed++) {
                clear();
                var hit = shell("{Peek:100b}");
                for (int i = 0; i < 20; i++) hit.tick();
                for (int i = 2; i < 7; i++) cmd("summon shulker " + i + " " + height + " 5 {NoAI:1b}");
                hit.getRandom().setSeed(new java.util.SplittableRandom(seed).nextLong());
                cmd("summon shulker_bullet 3.9 100.5 4.5 {Motion:[0.4d,0.0d,0.0d]}");
                find(EntityTypes.SHULKER_BULLET).getFirst().tick();
                if (hit.getX() != 4.5 || hit.getZ() != 4.5) moved++;
                copies += find(EntityTypes.SHULKER).size() - 6;
            }
            row("limit", height, moved, copies);
        }
        clear();
    }

    static void run(ServerLevel world) throws Exception {
        level = world;
        level.getGameRules().set(GameRules.SPAWN_MOBS, false, level.getServer());
        level.getServer().setDifficulty(Difficulty.NORMAL, true);
        MobProbe.forceArea(level, 1);
        player = wire.join(level, "Visitor");
        player.setNoGravity(true);
        player.setPos(12.5, 100, 4.5);
        player.setGameMode(GameType.CREATIVE);
        cmd("fill -6 99 -6 15 99 15 stone");
        saves();
        impacts();
        pushes();
        copyLimit();
        for (String data : List.of("{}", "{NoAI:1b,Peek:100b,Color:3b,AttachFace:5b}",
                "{NoAI:1b,Peek:30b,Color:18b,AttachFace:'east'}", "{Color:-1b,AttachFace:3b}")) {
            clear();
            Mob mob = shell(data);
            row("summon", data, tag(mob), mob.getArmorValue(), mob.getEyeHeight());
            player.setItemInHand(InteractionHand.MAIN_HAND, new ItemStack(net.minecraft.core.registries.BuiltInRegistries.ITEM.getValue(net.minecraft.resources.Identifier.parse("red_dye"))));
            row("dye", player.interactOn(mob, InteractionHand.MAIN_HAND, Vec3.ZERO), tag(mob).get("Color"));
            cmd("summon pig 4.5 101 4.5 {NoAI:1b}");
            var pig = find(EntityTypes.PIG).getFirst();
            for (int t = 1; t <= 24; t++) {
                level.tick(() -> true);
                var nbt = tag(mob);
                row("lid", data, t, nbt.get("AttachFace"), nbt.get("Peek"), mob.getArmorValue(),
                    mob.getBoundingBox(), pig.getY(), wire.drain());
            }
        }
        clear();
        for (var suffix : List.of("", "[shulker/color=red]")) {
            clear();
            cmd("item replace entity Visitor weapon.mainhand with shulker_spawn_egg" + suffix);
            var click = new net.minecraft.world.phys.BlockHitResult(new Vec3(4.5, 100, 4.5), net.minecraft.core.Direction.UP, new BlockPos(4, 99, 4), false);
            player.gameMode.useItemOn(player, level, player.getMainHandItem(), InteractionHand.MAIN_HAND, click);
            for (var e : find(EntityTypes.SHULKER)) row("egg", tag(e), ((Mob)e).getArmorValue());
        }
        for (String material : List.of("air", "water", "lava", "stone", "ceiling", "wall")) {
            clear();
            var subject = shell("{Peek:30b}");
            if (material.equals("wall")) cmd("setblock 5 100 4 stone");
            if (material.equals("ceiling")) cmd("setblock 4 101 4 stone");
            if (List.of("air", "wall").contains(material)) cmd("setblock 4 99 4 air");
            else if (!material.equals("ceiling")) cmd("setblock 4 100 4 " + material);
            for (int t = 1; t <= 60; t++) {
                level.tick(() -> true);
                if (t == 1 || t == 60) row("support", material, t, subject.position(), tag(subject).get("AttachFace"),
                    tag(subject).get("Peek"), subject.getHealth(), wire.drain());
            }
            cmd("fill 4 100 4 5 101 4 air");
            cmd("setblock 4 99 4 stone");
        }
        for (String kind : List.of("minecart", "oak_boat")) {
            clear();
            cmd("summon " + kind + " 4.2 100 4.6 {Passengers:[{id:'minecraft:shulker',AttachFace:3b,Peek:30b}]}");
            level.tick(() -> true);
            var rider = find(EntityTypes.SHULKER).getFirst();
            row("ride", kind, rider.position(), tag(rider).get("AttachFace"), tag(rider).get("Peek"));
        }
        clear();
        cmd("summon pig 12.5 100 4.5 {NoAI:1b,UUID:[I;0,0,0,80]}");
        cmd("summon shulker_bullet 4.5 100.5 4.5 {Target:[I;0,0,0,80],Dir:5b,Steps:50,TXD:0.15d}");
        var guided = find(EntityTypes.SHULKER_BULLET).getFirst();
        var pig = (Mob)find(EntityTypes.PIG).getFirst();
        var viewer = new Viewer();
        var type = guided.getType();
        row("tracking", type.clientTrackingRange(), type.updateInterval(), type.trackDeltas());
        var tracker = new ServerEntity(level, guided, UpdateInterval.periodic(type.updateInterval()), type.trackDeltas(), viewer);
        tracker.sendChanges();
        for (int t = 1; t <= 60 && !guided.isRemoved(); t++) {
            level.tick(() -> true);
            viewer.tick = t;
            tracker.sendChanges();
            row("guide", t, MobProbe.vec12(guided.position()), MobProbe.vec12(guided.getDeltaMovement()),
                tag(guided).get("Steps"), tag(guided).get("Dir"), pig.getHealth(), pig.getActiveEffects(), wire.drain());
        }
        clear();
        cmd("summon shulker_bullet 5 100 5");
        var bullet = find(EntityTypes.SHULKER_BULLET).getFirst();
        player.attack(bullet);
        row("swat", bullet.isRemoved(), wire.drain());
        clear();
        cmd("summon shulker_bullet 5 101 5 {NoGravity:1b}");
        var floating = find(EntityTypes.SHULKER_BULLET).getFirst();
        cmd("summon arrow 4 101 5 {Motion:[1.0d,0.0d,0.0d]}");
        var arrow = find(EntityTypes.ARROW).getFirst();
        level.tick(() -> true);
        row("pierce", floating.isRemoved(), arrow.isRemoved(), arrow.position(), wire.drain());
        for (var kind : List.of("generic", "in_fire", "arrow", "out_of_world", "magic", "explosion")) {
            clear();
            cmd("summon shulker_bullet 5 101 5 {NoGravity:1b}");
            var shot = find(EntityTypes.SHULKER_BULLET).getFirst();
            cmd("damage @e[type=shulker_bullet,limit=1] 3 " + kind);
            row("damage", kind, shot.isRemoved(), wire.drain());
        }
        for (int peek : List.of(0, 100)) {
            int moved = 0, copies = 0;
            for (int seed = 0; seed < 256; seed++) {
                clear();
                var hit = shell("{Color:2b,Peek:" + peek + "b}");
                hit.getRandom().setSeed(new java.util.SplittableRandom(seed).nextLong());
                cmd("summon shulker_bullet 3.9 100.5 4.5 {Motion:[0.4d,0.0d,0.0d]}");
                level.tick(() -> true);
                if (hit.getX() != 4.5 || hit.getZ() != 4.5) moved++;
                copies += find(EntityTypes.SHULKER).size() - 1;
                if (seed == 0) row("strike", peek, hit.getHealth(), hit.getActiveEffects(), wire.drain());
            }
            row("copies", peek, moved, copies);
        }
        clear();
        for (int peek : List.of(0, 100)) {
            clear();
            var target = shell("{NoAI:1b,Peek:" + peek + "b}");
            cmd("summon arrow 3.8 100.5 4.5 {Motion:[1.0d,0.0d,0.0d]}");
            level.tick(() -> true);
            row("arrow", peek, target.getHealth(), wire.drain());
        }
        clear();
        cmd("summon shulker_bullet 4.5 101 4.5 {NoGravity:1b}");
        var still = find(EntityTypes.SHULKER_BULLET).getFirst();
        for (int i = 0; i < 1300 && !still.isRemoved(); i++) still.tick();
        row("lifetime", still.isRemoved(), still.position());
        clear();
        player.setGameMode(GameType.SURVIVAL);
        player.setPos(8.5, 100, 4.5);
        player.setYRot(90);
        player.setXRot(0);
        cmd("summon shulker 4 100 4 {UUID:[I;0,0,0,11],NoAI:1b}");
        player.setItemInHand(InteractionHand.MAIN_HAND, new ItemStack(Items.SHIELD));
        player.startUsingItem(InteractionHand.MAIN_HAND);
        for (int i = 0; i < 8; i++) {
            player.tick();
            player.doTick();
        }
        row("blocking", player.isBlocking(), player.getYRot());
        cmd("summon shulker_bullet 6.8 101 4.5 {Owner:[I;0,0,0,11],Motion:[0.4d,0.0d,0.0d]}");
        for (int i = 0; i < 5; i++) level.tick(() -> true);
        row("shield", player.getHealth(), player.getActiveEffects(), player.getMainHandItem().getDamageValue(), wire.drain());
        player.stopUsingItem();
        player.removeAllEffects();
        player.setHealth(20);
        player.setItemInHand(InteractionHand.MAIN_HAND, ItemStack.EMPTY);
        clear();
        int loot = 0, jumped = 0, experience = 0;
        for (int seed = 0; seed < 256; seed++) {
            var mob = shell("{Health:14f}");
            mob.getRandom().setSeed(new java.util.SplittableRandom(seed).nextLong());
            mob.hurtServer(level, level.damageSources().playerAttack(player), 1);
            if (!mob.position().equals(new Vec3(4.5, 100, 4.5))) jumped++;
            mob.hurtServer(level, level.damageSources().playerAttack(player), 100);
            loot += find(EntityTypes.ITEM).size();
            for (var orb : level.getEntitiesOfClass(ExperienceOrb.class, MobProbe.PLOT))
                experience += orb.getValue() * tag(orb).getIntOr("Count", 1);
            clear();
        }
        row("tally", jumped, loot, experience);
        var far = shell("{}");
        player.setPos(220, 100, 4.5);
        for (int i = 0; i < 700; i++) far.checkDespawn();
        row("far", far.isRemoved());
        player.setPos(12.5, 100, 4.5);
        clear();
        var shooter = shell("{}");
        player.setGameMode(GameType.SURVIVAL);
        for (int t = 1; t <= 240; t++) {
            player.setPos(12.5, 100, 4.5);
            player.setDeltaMovement(Vec3.ZERO);
            level.tick(() -> true);
            var shots = find(EntityTypes.SHULKER_BULLET);
            row("fight", t, tag(shooter).get("Peek"), shooter.getArmorValue(), player.getHealth(),
                player.getActiveEffects(), wire.drain());
            for (var b : shots) row("flight", t, tag(b));
        }
        player.setGameMode(GameType.CREATIVE);
        clear();
        cmd("summon shulker_bullet 5 105 5 {Motion:[0.1d,0.0d,0.0d]}");
        var shot = find(EntityTypes.SHULKER_BULLET).getFirst();
        for (int t = 0; t < 24 && !shot.isRemoved(); t++) {
            row("fall", t, MobProbe.vec12(shot.position()), MobProbe.vec12(shot.getDeltaMovement()), tag(shot));
            level.tick(() -> true);
        }
        row("floor", shot.isRemoved(), wire.drain());
        clear();
        var peaceful = shell("{}");
        cmd("summon shulker_bullet 5 105 5");
        level.getServer().setDifficulty(Difficulty.PEACEFUL, true);
        level.tick(() -> true);
        row("peaceful", peaceful.isRemoved(), find(EntityTypes.SHULKER_BULLET).size());
        level.getServer().setDifficulty(Difficulty.NORMAL, true);
        clear();
        cmd("setblock 5 100 5 blue_shulker_box{Items:[{Slot:2b,id:'minecraft:apple',count:3}]}");
        EndPlatformFeature.createEndPlatform(level, new BlockPos(5, 100, 5), true);
        for (var item : find(EntityTypes.ITEM)) if (!((ItemEntity)item).getItem().is(Items.COBBLESTONE)) row("platform", tag(item).get("Item"));
        clear();
        player.setPos(8.5, 100, 4.5);
        cmd("summon ender_dragon 24 100 4 {NoAI:1b,UUID:[I;0,0,0,81]}");
        var here = new BlockPos(8,100,4);
        level.getChunk(here).getListenerRegistry(here.getY() >> 4).register(new Ear(here));
        var json = com.google.gson.JsonParser.parseString("""
            {"criteria":{"met":{"trigger":"minecraft:player_interacted_with_entity",
             "conditions":{"item":{"items":"minecraft:glass_bottle"},"entity":{
              "type":"minecraft:entity_properties","entity":"this",
              "predicate":{"minecraft:entity_type":"minecraft:area_effect_cloud"}}}}}}
            """);
        var advancement = net.minecraft.advancements.Advancement.CODEC.parse(
            level.registryAccess().createSerializationContext(com.mojang.serialization.JsonOps.INSTANCE), json).getOrThrow();
        var criterion = new net.minecraft.advancements.AdvancementHolder(
            net.minecraft.resources.Identifier.parse("probe:bottle"), advancement);
        for (var mode : List.of(GameType.SURVIVAL, GameType.CREATIVE)) {
            player.setGameMode(mode);
            for (String data : List.of("{}", "{custom_particle:{type:'minecraft:dragon_breath',power:1.0f}}",
                    "{Owner:[I;0,0,0,81]}", "{Owner:[I;0,0,0,81],WaitTime:0}", "{Owner:[I;0,0,0,81],Radius:0.4f}", "{Owner:[I;0,0,0,82]}")) {
                cmd("summon area_effect_cloud 8.5 100 4.5 " + data);
                var cloud = find(EntityTypes.AREA_EFFECT_CLOUD).getFirst();
                player.getInventory().clearContent();
                player.setItemInHand(InteractionHand.MAIN_HAND, new ItemStack(Items.GLASS_BOTTLE));
                wire.drain();
                StandProbe.listen(player, criterion, advancement.criteria().get("met"));
                player.gameMode.useItem(player, level, player.getMainHandItem(), InteractionHand.MAIN_HAND);
                row("bottle", mode, data, tag(cloud), player.getMainHandItem(),
                    player.getInventory().countItem(Items.DRAGON_BREATH), wire.drain(),
                    player.getAdvancements().getOrStartProgress(criterion).isDone());
                player.getAdvancements().revoke(criterion, "met");
                cloud.discard();
            }
        }
        player.setGameMode(GameType.SURVIVAL);
        for (double gap : List.of(5.25, 5.31, 5.5, 6.5)) {
            cmd("summon area_effect_cloud " + (8.5 + gap) + " 100 4.5 {Owner:[I;0,0,0,81]}");
            var cloud = find(EntityTypes.AREA_EFFECT_CLOUD).getFirst();
            player.setItemInHand(InteractionHand.MAIN_HAND, new ItemStack(Items.GLASS_BOTTLE));
            player.gameMode.useItem(player, level, player.getMainHandItem(), InteractionHand.MAIN_HAND);
            row("reach", gap, tag(cloud).get("Radius"));
            cloud.discard();
        }
        level.getServer().getPlayerList().remove(player);
    }
}
