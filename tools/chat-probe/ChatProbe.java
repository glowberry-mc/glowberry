import com.mojang.authlib.GameProfile;
import io.netty.buffer.ByteBufUtil;
import io.netty.buffer.Unpooled;
import java.io.PrintWriter;
import java.nio.file.Path;
import java.security.KeyPairGenerator;
import java.security.Signature;
import java.time.Instant;
import java.util.*;
import net.minecraft.SharedConstants;
import net.minecraft.commands.arguments.ArgumentSignatures;
import net.minecraft.gametest.framework.GameTestServer;
import net.minecraft.network.RegistryFriendlyByteBuf;
import net.minecraft.network.chat.*;
import net.minecraft.network.codec.StreamCodec;
import net.minecraft.network.protocol.configuration.ClientboundResetChatPacket;
import net.minecraft.network.protocol.game.*;
import net.minecraft.server.Bootstrap;
import net.minecraft.server.level.*;
import net.minecraft.server.packs.repository.ServerPacksSource;
import net.minecraft.world.entity.player.ProfilePublicKey;
import net.minecraft.world.level.storage.LevelStorageSource;

/** Fresh test authority and player. Only public data and wire bodies leave the process. */
public record ChatProbe(PrintWriter out, ServerLevel world) {
    public static void main(String[] args) {
        try {
            SharedConstants.tryDetectVersion();
            Bootstrap.bootStrap();
            var storage = LevelStorageSource.createDefault(Path.of("worlds")).createAccess("chat");
            var packs = ServerPacksSource.createPackRepository(storage);
            var server = GameTestServer.create(Thread.currentThread(), storage, packs, Optional.empty(), false, 1);
            var initialise = GameTestServer.class.getDeclaredMethod("initServer");
            initialise.setAccessible(true);
            initialise.invoke(server);
            try (var out = new PrintWriter("vanilla.tsv")) {
                new ChatProbe(out, server.overworld()).run();
            }
            server.close();
        } catch (Exception failure) {
            failure.printStackTrace();
            System.exit(1);
        }
        System.exit(0);
    }

    private <T> void capture(String label, StreamCodec<? super RegistryFriendlyByteBuf, T> codec, T packet) {
        var buf = new RegistryFriendlyByteBuf(Unpooled.buffer(), world.registryAccess());
        codec.encode(buf, packet);
        out.println(label + "\t" + ByteBufUtil.hexDump(buf));
        buf.release();
    }

    private void run() throws Exception {
        var keys = KeyPairGenerator.getInstance("RSA");
        keys.initialize(2048);
        var authority = keys.generateKeyPair();
        var user = keys.generateKeyPair();
        var sender = new UUID(0, 1);
        var session = new UUID(0, 42);
        var until = Instant.parse("2100-01-01T00:00:00Z");
        out.println("authority\t" + HexFormat.of().formatHex(authority.getPublic().getEncoded()));
        var proof = Signature.getInstance("SHA1withRSA");
        proof.initSign(authority.getPrivate());
        proof.update(java.nio.ByteBuffer.allocate(24).putLong(0).putLong(1).putLong(until.toEpochMilli()).array());
        proof.update(user.getPublic().getEncoded());
        var key = new ProfilePublicKey.Data(until, user.getPublic(), proof.sign());
        var data = new RemoteChatSession.Data(session, key);
        capture("session", ServerboundChatSessionUpdatePacket.STREAM_CODEC, new ServerboundChatSessionUpdatePacket(data));
        var player = new ServerPlayer(world.getServer(), world, new GameProfile(sender, "alice"), ClientInformation.createDefault());
        player.connection = new net.minecraft.server.network.ServerGamePacketListenerImpl(world.getServer(),
            new net.minecraft.network.Connection(net.minecraft.network.protocol.PacketFlow.SERVERBOUND), player,
            net.minecraft.server.network.CommonListenerCookie.createInitial(player.getGameProfile(), false));
        player.setChatSession(new RemoteChatSession(session, new ProfilePublicKey(key)));
        capture("update", ClientboundPlayerInfoUpdatePacket.STREAM_CODEC, new ClientboundPlayerInfoUpdatePacket(
            ClientboundPlayerInfoUpdatePacket.Action.INITIALIZE_CHAT, player));
        var time = Instant.ofEpochMilli(1800000000123L);
        var seen = LastSeenMessages.EMPTY;
        for (int i = 0; i < 2; i++) {
            var body = new SignedMessageBody(i == 0 ? "hello" : "waves", time, 77L, seen);
            var signer = Signature.getInstance("SHA256withRSA");
            signer.initSign(user.getPrivate());
            PlayerChatMessage.updateSignature(signer::update, new SignedMessageLink(i, sender, session), body);
            var sig = new MessageSignature(signer.sign());
            var bits = new BitSet();
            if (i == 1) bits.set(19);
            var ack = new LastSeenMessages.Update(i, bits, seen.computeChecksum());
            if (i == 0) {
                capture("chat", ServerboundChatPacket.STREAM_CODEC, new ServerboundChatPacket("hello", time, 77L, Optional.of(sig), ack));
                capture("delete", ClientboundDeleteChatPacket.STREAM_CODEC, new ClientboundDeleteChatPacket(new MessageSignature.Packed(sig)));
            } else {
                var args = new ArgumentSignatures(List.of(new ArgumentSignatures.Entry("action", sig)));
                capture("command", ServerboundChatCommandSignedPacket.STREAM_CODEC, new ServerboundChatCommandSignedPacket("me waves", time, 77L, args, ack));
            }
            var type = new ChatType.Bound(world.registryAccess().getOrThrow(i == 0 ? ChatType.CHAT : ChatType.EMOTE_COMMAND), player.getDisplayName(), Optional.empty());
            capture("relay" + i, ClientboundPlayerChatPacket.STREAM_CODEC, new ClientboundPlayerChatPacket(i, sender, i, Optional.of(sig),
                body.pack(MessageSignatureCache.createDefault()), Optional.empty(), FilterMask.PASS_THROUGH, type));
            seen = new LastSeenMessages(List.of(sig));
        }
        var replacement = new UUID(0, 43);
        var expiry = until.plusSeconds(3600);
        proof.update(java.nio.ByteBuffer.allocate(24).putLong(0).putLong(1).putLong(expiry.toEpochMilli()).array());
        proof.update(user.getPublic().getEncoded());
        var renewed = new RemoteChatSession.Data(replacement, new ProfilePublicKey.Data(expiry, user.getPublic(), proof.sign()));
        capture("renewal", ServerboundChatSessionUpdatePacket.STREAM_CODEC, new ServerboundChatSessionUpdatePacket(renewed));
        var fresh = Signature.getInstance("SHA256withRSA");
        fresh.initSign(user.getPrivate());
        PlayerChatMessage.updateSignature(fresh::update, SignedMessageLink.root(sender, replacement),
            new SignedMessageBody("hello", time, 77L, LastSeenMessages.EMPTY));
        capture("renewed", ServerboundChatPacket.STREAM_CODEC, new ServerboundChatPacket("hello", time, 77L,
            Optional.of(new MessageSignature(fresh.sign())), new LastSeenMessages.Update(0, new BitSet(), (byte) 1)));
        capture("ack", ServerboundChatAckPacket.STREAM_CODEC, new ServerboundChatAckPacket(2));
        capture("reset", ClientboundResetChatPacket.STREAM_CODEC, ClientboundResetChatPacket.INSTANCE);
    }
}
