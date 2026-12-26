import java.io.PrintWriter;
import java.util.List;
import net.minecraft.core.BlockPos;
import net.minecraft.network.protocol.game.*;
import net.minecraft.server.level.ClientInformation;
import net.minecraft.server.level.ServerLevel;
import net.minecraft.world.entity.EntityType;
import net.minecraft.world.level.gamerules.GameRules;

/** Samples the edges of entity tracking and the first ticks after a command load. */
public final class EntityProbe {
    static ServerLevel world;
    static PrintWriter out;

    public static void main(String[] args) {
        try (var file = new PrintWriter("entities.txt")) {
            out = file;
            TrialProbe.run(new String[0]);
            world = TrialProbe.players.getFirst().level();
            world.getGameRules().set(GameRules.SPAWN_MOBS, false, world.getServer());
            for (int server : List.of(2, 3, 5)) {
                world.getServer().getPlayerList().setViewDistance(server);
                for (int client : List.of(2, 4, 6)) range(server, client);
            }
            samples();
        } catch (Throwable error) {
            error.printStackTrace();
            System.exit(1);
        }
        System.exit(0);
    }

    static void cmd(String line) {
        TrialProbe.command(world.getServer(), line);
    }

    static void range(int server, int client) throws Exception {
        var player = TrialProbe.players.getFirst();
        var old = player.clientInformation();
        player.updateOptions(new ClientInformation(old.language(), client, old.chatVisibility(),
            old.chatColors(), old.modelCustomisation(), old.mainHand(), old.textFilteringEnabled(),
            old.allowsListing(), old.particleStatus()));
        world.getChunkSource().move(player);
        for (int i = 0; i < 40; i++) TrialProbe.step(world);
        var packets = TrialProbe.recorders.getFirst().packets;
        packets.clear();
        for (int d : List.of(16, 17, 30, 32, 33, 47, 48, 49, 64, 65, 80, 81)) {
            for (String type : List.of("minecart", "cow", "snowball", "armor_stand")) {
                cmd("summon " + type + " " + (8.5 + d) + " 160 8.5 {NoAI:1b,NoGravity:1b}");
            }
        }
        for (int i = 0; i < 4; i++) TrialProbe.step(world);
        for (String type : List.of("minecart", "cow", "snowball", "armor_stand")) {
            out.println(server + "/" + client + " " + type + " " + packets.stream()
                .filter(p -> p instanceof ClientboundAddEntityPacket a && EntityType.getKey(a.getType()).getPath().equals(type))
                .map(p -> ((ClientboundAddEntityPacket)p).getX() - 8.5).sorted().toList());
        }
        for (var entity : TrialProbe.entities(world)) entity.discard();
    }

    static void samples() throws Exception {
        cmd("fill 0 159 0 15 159 15 stone");
        cmd("setblock 8 160 8 chest");
        for (String edit : List.of("{}", "{Lock:42,unknown:1}", "{Lock:'x',data:{a:1},lock:{items:'stick'}}",
                "{Items:[{Slot:1b,id:bundle,count:1,components:{bundle_contents:[{id:stone,count:1}]}}]}", "{Items:[{Slot:0b,id:stone,count:1}]}",
                "{Items:[{Slot:1b,id:'minecraft:dirt',count:2}]}")) {
            cmd("data merge block 8 160 8 " + edit);
            out.println(edit + " " + world.getBlockEntity(new BlockPos(8,160,8)).saveWithFullMetadata(world.registryAccess()));
        }
        cmd("time set midnight");
        for (String riders : List.of("cow", "pig,cow", "zombie,villager", "villager,zombie", "pig,zombie")) {
            String seats = "{id:" + riders.replace(",", ",NoAI:1b},{id:") + ",NoAI:1b}";
            cmd("summon camel 12.5 160 12.5 {NoAI:1b,Passengers:[" + seats + "]}");
            TrialProbe.step(world);
            for (var e : TrialProbe.entities(world)) {
                out.println(riders + " " + EntityType.getKey(e.getType()) + " " + e.position());
                e.discard();
            }
        }
        cmd("setblock 6 160 6 red_bed[facing=south,occupied=true]");
        cmd("setblock 6 160 7 red_bed[facing=south,part=head,occupied=true]");
        out.println(world.getBlockState(new BlockPos(6,160,7)));
        cmd("summon villager 6.5 160.5625 7.5 {sleeping_pos:[I;6,160,7],Brain:{memories:{'minecraft:home':{value:{dimension:'minecraft:overworld',pos:[I;6,160,7]}}}}}");
        cmd("setblock 1 160 12 red_bed[facing=south]");
        cmd("setblock 1 160 13 red_bed[facing=south,part=head]");
        cmd("summon villager 1.5 160.5625 13.5 {sleeping_pos:[I;1,160,13],Brain:{memories:{'minecraft:home':{value:{dimension:'minecraft:overworld',pos:[I;1,160,13]}}}}}");
        cmd("summon zombie 4.5 195 4.5 {FallFlying:1b,equipment:{chest:{id:elytra}},Motion:[0.3d,0d,0d]}");
        cmd("summon tnt 1 175 1 {NoGravity:1b,fuse:100}");
        cmd("summon cow 3 175 1 {NoAI:1b,Motion:[0.4d,-0.5d,0.1d]}");
        cmd("summon cow 5 175 1 {FallFlying:1b,Motion:[0d,-0.5d,0d]}");
        cmd("summon cow 7 175 1 {FallFlying:1b,Motion:[0d,-0.5d,0d],equipment:{chest:{id:elytra}}}");
        cmd("summon cow 9 175 1 {Motion:[0d,-0.5d,0d],equipment:{chest:{id:elytra}}}");
        cmd("summon cow 11 175 1 {NoAI:1b,FallFlying:1b,Motion:[0d,-0.5d,0d],equipment:{chest:{id:elytra}}}");
        var packets = TrialProbe.recorders.getFirst().packets;
        packets.clear();
        cmd("summon snowball 1 165 5");
        cmd("summon egg 3 165 5 {OnGround:1b}");
        cmd("summon area_effect_cloud 5 165 5 {OnGround:1b,Duration:100}");
        cmd("summon evoker_fangs 7 165 5 {Warmup:50}");
        cmd("summon ominous_item_spawner 9 165 5 {spawn_item_after_ticks:50L,item:{id:stone,count:1}}");
        for (int i = 0; i <= 40; i++) {
            if (i == 4) {
                cmd("tp @e[type=zombie] 4.5 185 4.5");
                cmd("tp @e[type=villager,x=6,y=160,z=7,distance=..2] 10.5 160 8.5");
                cmd("tp @e[type=villager,x=1,y=160,z=13,distance=..2] 5.5 160 13.5");
                for (String type : List.of("evoker_fangs", "ominous_item_spawner", "snowball", "area_effect_cloud"))
                    cmd("tp @e[type=" + type + "] 8 166 8");
            }
            if (i >= 9 && i <= 14) {
                for (String type : List.of("evoker_fangs", "ominous_item_spawner"))
                    cmd("tp @e[type=" + type + "] " + i + " 166 8");
            }
            if (i > 0) TrialProbe.step(world);
            for (var entity : TrialProbe.entities(world)) {
                String type = EntityType.getKey(entity.getType()).getPath();
                if (type.equals("item")) continue;
                if (i <= 5 || i == 10 || i == 20 || i == 40 && type.equals("villager")) {
                    var nbt = TrialProbe.save(entity);
                    out.println(i + " " + type + " " + entity.position() + " " + entity.getDeltaMovement()
                        + " ground=" + nbt.get("OnGround") + " glide=" + nbt.get("FallFlying") + " bed=" + nbt.get("sleeping_pos")
                        + " gear=" + nbt.get("equipment"));
                }
                for (var p : packets) {
                    if (p instanceof ClientboundTeleportEntityPacket t && t.id() == entity.getId()
                        || p instanceof ClientboundEntityPositionSyncPacket s && s.id() == entity.getId()
                        || p instanceof ClientboundMoveEntityPacket move && move.getEntity(world) == entity
                        || p instanceof ClientboundAddEntityPacket a && a.getId() == entity.getId())
                        out.println(i + " " + type + " " + p.getClass().getSimpleName());
                }
            }
            packets.clear();
        }
    }
}
