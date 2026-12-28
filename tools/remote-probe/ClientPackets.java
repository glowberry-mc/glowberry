import io.netty.buffer.ByteBufUtil;
import io.netty.buffer.Unpooled;
import java.util.*;
import net.minecraft.network.FriendlyByteBuf;
import net.minecraft.network.protocol.common.*;
import net.minecraft.network.protocol.cookie.ClientboundCookieRequestPacket;
import net.minecraft.network.protocol.game.ClientboundStartConfigurationPacket;
import net.minecraft.resources.Identifier;

// Stock has no command for these. Drive its packet codecs directly.
public class ClientPackets {
    public static void main(String[] args) {
        var buf = new FriendlyByteBuf(Unpooled.buffer());
        var key = Identifier.parse("demo:key");
        var id = new UUID(0, 42);
        ClientboundResourcePackPushPacket.STREAM_CODEC.encode(buf,
            new ClientboundResourcePackPushPacket(id, "https://example.org/a", "", true, Optional.empty()));
        ClientboundResourcePackPopPacket.STREAM_CODEC.encode(buf, new ClientboundResourcePackPopPacket(Optional.of(id)));
        ClientboundResourcePackPopPacket.STREAM_CODEC.encode(buf, new ClientboundResourcePackPopPacket(Optional.empty()));
        ClientboundStoreCookiePacket.STREAM_CODEC.encode(buf, new ClientboundStoreCookiePacket(key, new byte[]{0, -1}));
        ClientboundCookieRequestPacket.STREAM_CODEC.encode(buf, new ClientboundCookieRequestPacket(key));
        ClientboundCustomReportDetailsPacket.STREAM_CODEC.encode(buf, new ClientboundCustomReportDetailsPacket(Map.of("Build", "42")));
        ClientboundStartConfigurationPacket.STREAM_CODEC.encode(buf, ClientboundStartConfigurationPacket.INSTANCE);
        System.out.println(ByteBufUtil.hexDump(buf));
    }
}
