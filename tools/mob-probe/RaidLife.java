import java.util.ArrayList;
import java.util.List;
import net.minecraft.core.GlobalPos;
import net.minecraft.nbt.CompoundTag;
import net.minecraft.util.ProblemReporter;
import net.minecraft.world.effect.MobEffects;
import net.minecraft.world.entity.*;
import net.minecraft.world.entity.ai.memory.MemoryModuleType;
import net.minecraft.world.entity.item.ItemEntity;
import net.minecraft.world.entity.npc.villager.Villager;
import net.minecraft.world.entity.projectile.Projectile;
import net.minecraft.world.entity.raid.Raider;
import net.minecraft.world.level.GameType;
import net.minecraft.world.level.storage.TagValueInput;
import net.minecraft.world.phys.Vec3;

/** Village plots use the same flat world and packet listener as the wave recordings. */
final class RaidLife extends RaidProbe {
    static void record() throws Exception {
        force(world, 6);
        visibility();
        wandering();
        interruptedWalk();
        poses();
        bells();
        gifts();
        delayedHero();
        reloadedHero();
        shelter();
        aid();
        defeat();
    }

    static void visibility() throws Exception {
        for (String mode : List.of("sneak", "invisible")) {
            reset();
            var hero = new Client("Quiet").join(world, 10.5, -60, 8.5);
            omen(hero, MobEffects.HERO_OF_THE_VILLAGE, 30000, 0);
            if (mode.equals("invisible")) omen(hero, MobEffects.INVISIBILITY, 30000, 0);
            for (double d : new double[]{1, 2, 2.5, 3, 4, 12, 12.8, 13, 15}) {
                travel(hero, 8.5 + d, 8.5);
                var v = donor("none");
                boolean seen = false, gift = false;
                for (int t = 1; t <= 700; t++) {
                    hero.player.setShiftKeyDown(mode.equals("sneak"));
                    v.setPos(8.5, -60, 8.5);
                    v.setDeltaMovement(Vec3.ZERO);
                    step();
                    seen |= v.getBrain().getMemory(MemoryModuleType.NEAREST_VISIBLE_PLAYER).orElse(null) == hero.player;
                    for (var e : world.getAllEntities()) if (e instanceof ItemEntity item && item.isAlive()) {
                        gift = true;
                        item.discard();
                    }
                }
                dump.printf("sight %s %s %b %b%n", mode, d, seen, gift);
                v.discard();
            }
        }
    }

    static void wandering() throws Exception {
        for (String plot : List.of("alarm", "warn", "raid")) {
            // Most villagers stay put once raiders come, so it takes many to average out.
            int trials = plot.equals("raid") ? 192 : 24;
            for (int trial = 0; trial < trials; trial++) {
                world.getRandom().setSeed(4001L * trial);
                if (plot.equals("alarm")) {
                    reset();
                    site("bell", HOME, false);
                } else {
                    var hero = open(0);
                    hero.player.setGameMode(GameType.CREATIVE);
                    site("composter", HOME.south(2), true);
                    clear(HOME);
                    if (plot.equals("raid")) wave();
                }
                var v = donor("none");
                v.getRandom().setSeed(2137L * trial);
                v.setPos(12.5, -60, 8.5);
                v.setPermanentlyInvulnerable(true);
                if (plot.equals("alarm")) site("redstone_block", HOME.south(), false);
                double far = 0;
                for (int t = 1; t <= 200; t++) {
                    step();
                    for (var r : raiders()) r.setNoAi(true);
                    far = Math.max(far, Math.hypot(v.getX() - 12.5, v.getZ() - 8.5));
                }
                dump.printf("wander %s %d %.3f %s%n", plot, trial, far, v.getBrain().getActiveNonCoreActivity());
                clear(HOME);
                clear(HOME.south());
                clear(HOME.south(2));
            }
        }
    }

    /** A bell reaches a villager already out walking, with no bed in range. */
    static void interruptedWalk() throws Exception {
        for (int d : new int[]{4, 20}) {
            for (int trial = 0; trial < 24; trial++) {
                reset();
                site("bell", HOME, false);
                var v = add(EntityTypes.VILLAGER, 8.5 + d, -60, 8.5);
                v.getRandom().setSeed(2137L * trial);
                for (int t = 0; t < 150 && v.getNavigation().isDone(); t++) step();
                var start = v.position();
                boolean walking = !v.getNavigation().isDone();
                site("redstone_block", HOME.south(), false);
                double far = 0;
                for (int t = 0; t < 300; t++) {
                    step();
                    far = Math.max(far, start.distanceTo(v.position()));
                }
                dump.printf("walk %d %b %.3f%n", d, walking, far);
                clear(HOME.south());
                clear(HOME);
            }
        }
    }

    static void poses() throws Exception {
        var hero = open(0);
        hero.player.setGameMode(GameType.CREATIVE);
        wave();
        reserve();
        var witch = (Raider) volunteer(EntityTypes.WITCH, 8.5, 8.5);
        var mage = (Raider) volunteer(EntityTypes.EVOKER, 5.5, 8.5);
        var axe = (Raider) volunteer(EntityTypes.VINDICATOR, 6.5, 10.5);
        run(25);
        var group = List.of(witch, mage, axe);
        var target = add(EntityTypes.VILLAGER, 12.5, -60, 10.5);
        target.setNoAi(true);
        witch.setHealth(4);
        witch.getRandom().setSeed(234567);
        for (var r : group) {
            r.setNoAi(false);
            r.setTarget(target);
        }
        int loss = 0;
        for (int t = 1; t <= 300; t++) {
            step();
            if (loss == 0) {
                axe.setPos(6.5, -60, 10.5);
                target.setHealth(20);
            }
            if (loss == 0 && !witch.getMainHandItem().isEmpty() && axe.isAggressive() && t >= 8) {
                loss = t;
                target.discard();
                clear(HOME);
            }
            if (loss != 0 && t - loss <= 120) {
                for (var r : group) {
                    var data = r.getEntityData().getNonDefaultValues();
                    String fields = "";
                    if (data != null) for (var f : data) if (f.id() >= 15) fields += " " + f.id() + "=" + f.value();
                    dump.printf("pose %s %d %b %b %s%s%n", kind(r), t - loss, r.isCelebrating(),
                        r.isAggressive(), r.getMainHandItem(), fields);
                }
            }
        }
        clear(HOME);
    }

    static void bells() throws Exception {
        // 34 walks in, 35 spawns after the ring and 36 hears a second ring during resonance.
        for (int trigger : new int[]{-1, 0, 31, 32, 33, 34, 35, 36}) {
            reset();
            site("bell", HOME, false);
            var hero = new Client("Listener").join(world, 8.5, -60, 6.5);
            var targets = new ArrayList<Mob>();
            if (trigger >= 0) targets.add(add(EntityTypes.PILLAGER, 8.5 + trigger, -60, 8.5));
            for (int d : new int[]{33, 47, 48, 49}) targets.add(add(EntityTypes.WITCH, 8.5, -60, 8.5 + d));
            targets.add(add(EntityTypes.ZOMBIE, 6.5, -60, 8.5));
            for (var m : targets) m.setNoAi(true);
            var villagers = new ArrayList<Villager>();
            for (int d : new int[]{12, 31, 32, 33}) villagers.add((Villager)add(EntityTypes.VILLAGER, 8.5 - d, -60, 8.5));
            site(BED, HOME.offset(-18, 0, 0), false);
            quiet();
            String last = "";
            for (int t = 1; t <= 330; t++) {
                if (trigger == 34 && t == 20) targets.getFirst().setPos(18.5, -60, 8.5);
                if (trigger == 35 && t == 20) add(EntityTypes.PILLAGER, 18.5, -60, 8.5).setNoAi(true);
                if (trigger == 36 && t == 1) targets.getFirst().setPos(18.5, -60, 8.5);
                if (trigger == 36 && t == 10) clear(HOME.south());
                if (t == 1 || trigger == 36 && t == 11) site("redstone_block", HOME.south(), false);
                step();
                for (var e : hero.events) if (e.contains("block.bell")) dump.printf("bell %d %d %s%n", trigger, t, e);
                quiet();
                for (var m : targets) {
                    var effect = m.getEffect(MobEffects.GLOWING);
                    if (effect != null && (effect.getDuration() == 60 || effect.getDuration() == 1))
                        dump.printf("glow %d %d %d %s %d %b %b %b%n", trigger, t, targets.indexOf(m), kind(m),
                            effect.getDuration(), effect.isAmbient(), effect.isVisible(), effect.showIcon());
                }
                var v = villagers.getFirst();
                var state = villagers.stream().map(m -> m.getBrain().hasMemoryValue(MemoryModuleType.HEARD_BELL_TIME) ? "1" : "0").reduce("", String::concat)
                    + " " + v.getBrain().getActiveNonCoreActivity() + " " + v.getBrain().getMemory(MemoryModuleType.HIDING_PLACE);
                if (!state.equals(last) || t == 15) dump.printf("hide %d %d %s %s%n", trigger, t, state, mind(v));
                last = state;
            }
            clear(HOME.south());
            clear(HOME);
            clear(HOME.offset(-18, 0, 0));
        }
        dump.flush();
    }

    static Villager donor(String job) {
        var tag = new CompoundTag();
        var data = new CompoundTag();
        data.putString("type", "minecraft:plains");
        data.putString("profession", "minecraft:" + (job.equals("baby") ? "none" : job));
        data.putInt("level", 2);
        tag.put("VillagerData", data);
        tag.putInt("Xp", 10);
        var v = EntityTypes.VILLAGER.create(world, EntitySpawnReason.COMMAND);
        v.load(TagValueInput.create(ProblemReporter.DISCARDING, world.registryAccess(), tag));
        if (job.equals("baby")) v.setAge(-24000);
        v.setPos(8.5, -60, 8.5);
        world.addFreshEntity(v);
        return v;
    }

    static void gifts() throws Exception {
        reset();
        var hero = new Client("Gift").join(world, 10.5, -60, 8.5);
        omen(hero, MobEffects.HERO_OF_THE_VILLAGE, 1000000, 1);
        for (var job : List.of("armorer", "butcher", "cartographer", "cleric", "farmer", "fisherman",
                "fletcher", "leatherworker", "librarian", "mason", "shepherd", "toolsmith", "weaponsmith", "none", "nitwit", "baby")) {
            for (int d : job.equals("none") ? new int[]{2, 4, 5, 6, 15, 16, 17} : new int[]{2}) {
                travel(hero, 8.5 + d, 8.5);
                var v = donor(job);
                v.getRandom().setSeed(31L * d + job.hashCode());
                int last = 0;
                for (int t = 1; t <= (d == 2 && job.equals("none") ? 180000 : 1300); t++) {
                    v.setPos(8.5, -60, 8.5);
                    v.setDeltaMovement(Vec3.ZERO);
                    step();
                    if (d >= 5 && t == 650) dump.printf("near %d %b%n", d,
                        v.getBrain().getMemory(MemoryModuleType.NEAREST_VISIBLE_PLAYER).orElse(null) == hero.player);
                    for (var e : world.getAllEntities()) if (e instanceof ItemEntity item && item.isAlive()) {
                        dump.printf("gift %s %d %d %s %s %s%n", job, d, t, item.getItem(), at(item.position()), at(item.getDeltaMovement()));
                        item.discard();
                        last = t;
                    }
                    if (last > 0 && !(job.equals("none") && d == 2)) break;
                }
                if (last == 0) dump.printf("miss %s %d%n", job, d);
                v.discard();
                dump.flush();
            }
        }
    }

    static void delayedHero() throws Exception {
        reset();
        var hero = new Client("Visitor").join(world, 10.5, -60, 8.5);
        var v = donor("none");
        for (int t = 1; t <= 1600; t++) {
            if (t == 901) omen(hero, MobEffects.HERO_OF_THE_VILLAGE, 1200, 0);
            v.setPos(8.5, -60, 8.5);
            v.setDeltaMovement(Vec3.ZERO);
            step();
            for (var e : world.getAllEntities()) if (e instanceof ItemEntity item && item.isAlive()) {
                dump.printf("late %d %s%n", t - 900, item.getItem());
                return;
            }
        }
        throw new IllegalStateException("No gift");
    }

    static void reloadedHero() throws Exception {
        reset();
        var hero = new Client("Return").join(world, 10.5, -60, 8.5);
        omen(hero, MobEffects.HERO_OF_THE_VILLAGE, 3000, 0);
        var v = donor("none");
        for (int t = 1; t <= 1300; t++) {
            if (t == 501) {
                var saved = save(v);
                v.discard();
                step();
                v = EntityTypes.VILLAGER.create(world, EntitySpawnReason.COMMAND);
                v.load(TagValueInput.create(ProblemReporter.DISCARDING, world.registryAccess(), saved));
                if (!world.addFreshEntity(v)) throw new IllegalStateException("Could not reload donor");
            }
            v.setPos(8.5, -60, 8.5);
            v.setDeltaMovement(Vec3.ZERO);
            step();
            for (var e : world.getAllEntities()) if (e instanceof ItemEntity item && item.isAlive()) {
                dump.printf("reloaded %d %s%n", t - 500, item.getItem());
                return;
            }
        }
        throw new IllegalStateException("No gift after reload");
    }

    static void shelter() throws Exception {
        for (int trial = 0; trial < 32; trial++) {
            world.getRandom().setSeed(10007L * trial);
            var hero = open(0);
            hero.player.setGameMode(GameType.CREATIVE);
            var v = donor("none");
            v.getRandom().setSeed(3241L * trial);
            v.getBrain().setMemory(MemoryModuleType.HOME, GlobalPos.of(world.dimension(), HOME));
            v.setPermanentlyInvulnerable(true);
            if (trial % 2 == 0) {
                site("bell", HOME.south(2), false);
                v.getBrain().setMemory(MemoryModuleType.MEETING_POINT, GlobalPos.of(world.dimension(), HOME.south(2)));
            }
            String last = "";
            for (int t = 1; t <= 750; t++) {
                if (t <= 300) v.setPos(8.5, -60, 11.5);
                if (t == 301) { v.setPos(14.5, -60, 8.5); v.getNavigation().stop(); }
                if (t == 501) world.getGameRules().set(net.minecraft.world.level.gamerules.GameRules.RAIDS, false, server);
                step();
                for (var r : raiders()) r.setNoAi(true);
                for (var e : hero.events) if (e.contains("block.bell")) dump.printf("alarm %d %d %s%n", trial, t, e);
                quiet();
                String state = v.getBrain().getActiveNonCoreActivity() + " " + v.getBrain().getMemory(MemoryModuleType.HIDING_PLACE);
                if (!state.equals(last) || t == 350 || t == 500 || t == 750)
                    dump.printf("shelter %d %d %s %s%n", trial, t, state, mind(v));
                last = state;
            }
            clear(HOME);
            clear(HOME.south(2));
        }
        dump.flush();
    }

    static void aid() throws Exception {
        var hero = open(0);
        hero.player.setGameMode(GameType.SPECTATOR);
        wave();
        var keep = reserve();
        var ally = (Raider)volunteer(EntityTypes.RAVAGER, 15.5, 8.5);
        var witch = (Raider)volunteer(EntityTypes.WITCH, 11.5, 8.5);
        run(25);
        for (var r : raiders()) if (r != keep && r != ally && r != witch) r.discard();
        rows("healers");
        witch.setNoAi(false);
        witch.getRandom().setSeed(234567);
        for (int hp : new int[]{100, 5, 4, 3}) {
            for (int t = 1; t <= 4000; t++) {
                if (t % 200 == 1) witch.getRandom().setSeed(1009L * hp + t);
                ally.setHealth(hp);
                witch.setPos(11.5, -60, 8.5);
                witch.setDeltaMovement(Vec3.ZERO);
                step();
                for (var e : world.getAllEntities()) if (e instanceof Projectile p && e.tickCount == 0)
                    dump.printf("aid %d %d %s%n", hp, t, save(p).get("Item"));
            }
        }
        for (int d : new int[]{20, 17, 16, 15, 11, 10, 9, 4}) {
            int targets = 0, shots = 0;
            for (int t = 1; t <= 600; t++) {
                ally.setPos(11.5 + d, -60, 8.5);
                witch.setPos(11.5, -60, 8.5);
                witch.setDeltaMovement(Vec3.ZERO);
                step();
                if (witch.getTarget() == ally) targets++;
                for (var e : world.getAllEntities()) if (e instanceof Projectile p && e.tickCount == 0) shots++;
            }
            dump.printf("medic %d %d %d%n", d, targets, shots);
        }
        // Obstruct sight on both phases of the two tick goal update.
        for (int phase = 0; phase <= 1; phase++) {
            for (int t = 0; t < 200 && witch.getTarget() != ally; t++) step();
            if (witch.getTarget() != ally) throw new IllegalStateException("Missing patient");
            if (((witch.getId() + witch.tickCount) & 1) != phase) step();
            for (int y = 0; y <= 3; y++) site("stone", HOME.offset(5, y, 0), false);
            int held = 0;
            for (int t = 1; t <= 200; t++) {
                witch.setPos(11.5, -60, 8.5);
                witch.setDeltaMovement(Vec3.ZERO);
                step();
                if (witch.getTarget() == ally) held = t;
            }
            dump.printf("behind %d %d%n", phase, held);
            for (int y = 0; y <= 3; y++) clear(HOME.offset(5, y, 0));
        }
        ally.discard();
        // An outsider may arrive partway through the witch's attack cycle.
        for (int trial = 0; trial < 12; trial++) {
            witch.getRandom().setSeed(10007L * trial);
            for (var type : List.of(EntityTypes.WITCH, EntityTypes.PILLAGER)) {
                var neighbour = (Raider)add(type, 15.5, -60, 8.5);
                neighbour.setCanJoinRaid(false);
                neighbour.setNoAi(true);
                int targets = 0;
                for (int t = 1; t <= 300; t++) {
                    witch.setPos(11.5, -60, 8.5);
                    witch.setDeltaMovement(Vec3.ZERO);
                    neighbour.setPos(15.5, -60, 8.5);
                    step();
                    if (witch.getTarget() == neighbour) targets++;
                }
                dump.printf("outsider %s %d%n", kind(neighbour), targets);
                neighbour.discard();
            }
        }
        clear(HOME);
        dump.flush();
    }

    static void defeat() throws Exception {
        for (int trial = 0; trial < 40; trial++) {
            world.getRandom().setSeed(10007L * trial);
            var hero = open(0);
            hero.player.setGameMode(GameType.CREATIVE);
            wave();
            var group = new ArrayList<Raider>();
            for (var type : List.of(EntityTypes.PILLAGER, EntityTypes.VINDICATOR, EntityTypes.EVOKER, EntityTypes.RAVAGER, EntityTypes.WITCH))
                group.add((Raider)volunteer(type, 4.5 + 3 * group.size(), 8.5));
            run(25);
            for (var r : raiders()) if (!group.contains(r)) r.discard();
            for (var r : group) {
                r.getRandom().setSeed(65537L * trial + group.indexOf(r));
                r.setNoAi(false);
            }
            loud = true;
            quiet();
            clear(HOME);
            int patients = 0, potions = 0;
            int[] first = new int[5], last = new int[5], jumps = new int[5], sounds = new int[5];
            for (int t = 1; t <= 620; t++) {
                step();
                if (group.getLast().getTarget() instanceof Raider) patients++;
                for (var e : world.getAllEntities()) if (e instanceof Projectile p && e.tickCount == 0) potions++;
                for (int i = 0; i < group.size(); i++) {
                    var r = group.get(i);
                    if (r.isCelebrating()) {
                        if (first[i] == 0) {
                            first[i] = t;
                            if (trial == 0) for (var field : r.getEntityData().getNonDefaultValues())
                                if (field.id() >= 16) dump.printf("flag %s %d %s%n", kind(r), field.id(), field.value());
                        }
                        last[i] = t;
                        if (r.getDeltaMovement().y > 0.3) jumps[i]++;
                    }
                    for (String e : hero.events) if (e.contains("entity." + kind(r) + ".celebrate")) sounds[i]++;
                }
                if (trial == 0) for (var e : hero.events) if (e.contains("celebrate") || e.startsWith("data:"))
                    dump.printf("party %d %s%n", t, e);
                quiet();
            }
            for (int i = 0; i < group.size(); i++)
                dump.printf("loss %s %d %d %d %d%n", kind(group.get(i)), first[i], last[i], jumps[i], sounds[i]);
            dump.printf("lost-aid %d %d %d%n", trial, patients, potions);
            loud = false;
            dump.flush();
        }
    }
}
