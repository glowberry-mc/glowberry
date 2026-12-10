import io.netty.buffer.Unpooled;
import java.io.PrintWriter;
import java.nio.file.Files;
import java.nio.file.Path;
import java.util.TreeMap;
import net.minecraft.SharedConstants;
import net.minecraft.commands.Commands;
import net.minecraft.network.protocol.common.ClientboundUpdateTagsPacket;
import net.minecraft.server.Bootstrap;
import net.minecraft.server.WorldLoader;
import net.minecraft.server.packs.repository.ServerPacksSource;
import net.minecraft.server.permissions.LevelBasedPermissionSet;
import net.minecraft.tags.TagNetworkSerialization;
import net.minecraft.util.Util;
import net.minecraft.world.level.WorldDataConfiguration;

/** Records the tags a stock vanilla server sends a joining client. */
public final class DatapackProbe {
    public static void main(String[] args) throws Exception {
        Path out = Path.of(args[0]);
        SharedConstants.tryDetectVersion();
        Bootstrap.bootStrap();
        try {
            // What a new world loads: the vanilla pack alone, no experiments.
            var packs = new WorldLoader.PackConfig(
                ServerPacksSource.createVanillaTrustedRepository(), WorldDataConfiguration.DEFAULT, false, false);
            var config = new WorldLoader.InitConfig(
                packs, Commands.CommandSelection.DEDICATED, LevelBasedPermissionSet.OWNER);
            var registries = Util.blockUntilDone(main -> WorldLoader.load(
                config,
                context -> new WorldLoader.DataLoadOutput<>(null, context.datapackDimensions()),
                (resources, managers, layers, nothing) -> {
                    resources.close();
                    return layers;
                },
                Util.backgroundExecutor(),
                main)).get();
            var tags = TagNetworkSerialization.serializeTagsToNetwork(registries);

            // The packet body, exactly as the configuration phase sends it.
            var buffer = Unpooled.buffer();
            ClientboundUpdateTagsPacket.STREAM_CODEC.encode(buffer, new ClientboundUpdateTagsPacket(tags));
            byte[] body = new byte[buffer.readableBytes()];
            buffer.readBytes(body);
            Files.write(out.resolve("update_tags.bin"), body);

            // The same as text, for reading and diffing. Vanilla keeps both
            // levels in hash maps, so only the member order means anything.
            var sorted = new TreeMap<String, TreeMap<String, String>>();
            tags.forEach((registry, payload) -> {
                var names = new TreeMap<String, String>();
                payload.tags().forEach((name, ids) -> {
                    var line = new StringBuilder();
                    ids.forEach(id -> line.append(' ').append(id));
                    names.put(name.toString(), line.toString());
                });
                sorted.put(registry.identifier().toString(), names);
            });
            try (var writer = new PrintWriter(Files.newBufferedWriter(out.resolve("tags.txt")))) {
                sorted.forEach((registry, names) ->
                    names.forEach((name, ids) -> writer.println(registry + " " + name + ids)));
            }
        } finally {
            Util.shutdownExecutors();
        }
    }
}
