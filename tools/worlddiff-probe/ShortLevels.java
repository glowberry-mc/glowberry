import java.util.UUID;
import com.mojang.authlib.GameProfile;
import net.minecraft.network.Connection;
import net.minecraft.network.protocol.PacketFlow;
import net.minecraft.server.level.ClientInformation;
import net.minecraft.server.level.ServerPlayer;
import net.minecraft.server.level.ServerLevel;
import net.minecraft.server.network.CommonListenerCookie;
import net.minecraft.server.network.ServerGamePacketListenerImpl;
import net.minecraft.world.InteractionHand;
import net.minecraft.world.entity.EquipmentSlot;
import net.minecraft.world.item.MapItem;
import net.minecraft.world.level.levelgen.VerticalAnchor;
import net.minecraft.world.level.levelgen.heightproviders.HeightProvider;
import net.minecraft.world.item.consume_effects.TeleportRandomlyConsumeEffect;

class ShortLevels {
    static void record(ServerLevel level) {
        var codec = net.minecraft.world.level.dimension.DimensionType.DIRECT_CODEC;
        var ops = level.registryAccess().createSerializationContext(com.mojang.serialization.JsonOps.INSTANCE);
        var type = codec.encodeStart(ops, level.dimensionType()).getOrThrow().getAsJsonObject();
        for (int height : new int[]{-1, 0, 1, level.getHeight(), level.getHeight() + 1}) {
            type.addProperty("logical_height", height);
            System.out.println("sample logical " + height + " " + codec.parse(ops, type).isSuccess());
        }
        var context = VerticalAnchor.Context.from(level);
        System.out.println("sample bounds " + context + " logical " + level.dimensionType().logicalHeight());
        for (String kind : new String[]{"very_biased_to_bottom", "trapezoid", "uniform"}) {
            for (int top : new int[]{-1, 0, 1, 7, 8, 9, 23}) {
                String extra = kind.startsWith("very") ? ",\"inner\":8" :
                    kind.equals("trapezoid") ? ",\"plateau\":7" : "";
                var json = com.google.gson.JsonParser.parseString("{\"type\":\"minecraft:" + kind +
                    "\",\"min_inclusive\":{\"absolute\":0},\"max_inclusive\":{\"absolute\":" + top + "}" + extra + "}");
                var provider = HeightProvider.CODEC.parse(com.mojang.serialization.JsonOps.INSTANCE, json).getOrThrow();
                var rng = net.minecraft.util.RandomSource.create(42);
                System.out.println("sample " + kind + " " + top + " " + provider.sample(rng, context) + " " + rng.nextLong());
            }
        }
        var server = level.getServer();
        var player = new ServerPlayer(server, level, new GameProfile(new UUID(0, 2), "Walker"), ClientInformation.createDefault());
        player.connection = new ServerGamePacketListenerImpl(server, new Connection(PacketFlow.SERVERBOUND),
            player, CommonListenerCookie.createInitial(player.getGameProfile(), false));
        var chart = MapItem.create(level, 0, 0, (byte)0, true, false);
        player.setItemInHand(InteractionHand.MAIN_HAND, chart);
        player.snapTo(0.5, level.getMinY()+6, 0.5, 90, 0);
        for (int t = 0; t < 16; t++) {
            server.getWorldData().overworldData().setGameTime(t*13);
            chart.getItem().inventoryTick(chart, level, player, EquipmentSlot.MAINHAND);
            var data = MapItem.getSavedData(chart, level);
            System.out.println("sample map " + t + " " + data.colors[64*128+64] + " " + data.getDecorations());
        }
        var effect = new TeleportRandomlyConsumeEffect();
        try {
            boolean moved = effect.apply(level, net.minecraft.world.item.Items.CHORUS_FRUIT.getDefaultInstance(), player);
            System.out.println("sample fruit " + moved + " " + player.position());
        } catch (IllegalArgumentException invalid) {
            System.out.println("sample fruit " + invalid);
        }
        System.out.println("sample sky " + level.getBrightness(net.minecraft.world.level.LightLayer.SKY,
            new net.minecraft.core.BlockPos(0, level.getMinY()+10, 0)));
    }
}
