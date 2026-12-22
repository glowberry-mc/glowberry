import com.google.gson.GsonBuilder;
import com.google.gson.JsonArray;
import com.google.gson.JsonNull;
import com.google.gson.JsonObject;
import java.io.File;
import java.nio.file.Files;
import java.nio.file.Path;
import java.util.Date;
import net.minecraft.SharedConstants;
import net.minecraft.server.Bootstrap;
import net.minecraft.server.notifications.EmptyNotificationService;
import net.minecraft.server.permissions.LevelBasedPermissionSet;
import net.minecraft.server.players.*;

/** Loads each case's admin lists, notes who is on them, then adds one entry to each. */
public final class ListProbe {
    static final NameAndId NEWCOMER = NameAndId.createOffline("Newcomer");

    public static void main(String[] args) throws Exception {
        SharedConstants.tryDetectVersion();
        Bootstrap.bootStrap();
        var trace = new JsonObject();
        try (var cases = Files.list(Path.of("before"))) {
            for (Path source : cases.sorted().toList()) {
                String name = source.getFileName().toString();
                Path work = Files.createDirectories(Path.of("after", name));
                try (var files = Files.list(source)) {
                    for (Path file : files.toList()) {
                        Files.copy(file, work.resolve(file.getFileName()));
                    }
                }
                var result = new JsonObject();
                var service = new EmptyNotificationService();
                result.add("ops", probe(new ServerOpList(file(work, "ops"), service),
                    new ServerOpListEntry(NEWCOMER, LevelBasedPermissionSet.OWNER, false)));
                result.add("whitelist", probe(new UserWhiteList(file(work, "whitelist"), service),
                    new UserWhiteListEntry(NEWCOMER)));
                result.add("banned-players", probe(new UserBanList(file(work, "banned-players"), service),
                    new UserBanListEntry(NEWCOMER, new Date(0), "Server", null, "testing")));
                result.add("banned-ips", probe(new IpBanList(file(work, "banned-ips"), service),
                    new IpBanListEntry("198.51.100.9", new Date(0), "Server", null, "testing")));
                trace.add(name, result);
            }
        }
        var gson = new GsonBuilder().setPrettyPrinting().serializeNulls().create();
        Files.writeString(Path.of("vanilla.json"), gson.toJson(trace) + "\n");
        // The bootstrap leaves threads running.
        System.exit(0);
    }

    static File file(Path work, String name) {
        return work.resolve(name + ".json").toFile();
    }

    static <K, V extends StoredUserEntry<K>> JsonObject probe(StoredUserList<K, V> list, V added) {
        var result = new JsonObject();
        try {
            list.load();
            result.add("error", JsonNull.INSTANCE);
        } catch (Exception error) {
            result.addProperty("error", error.toString());
        }
        var entries = new JsonArray();
        for (V entry : list.getEntries()) {
            entries.add(describe(entry));
        }
        result.add("entries", entries);
        try {
            list.add(added);
            list.save();
            result.add("save error", JsonNull.INSTANCE);
        } catch (Exception error) {
            result.addProperty("save error", error.toString());
        }
        return result;
    }

    static JsonObject describe(StoredUserEntry<?> entry) {
        var out = new JsonObject();
        if (entry.getUser() instanceof NameAndId player) {
            out.addProperty("uuid", player.id().toString());
            out.addProperty("name", player.name());
        } else {
            out.addProperty("ip", String.valueOf(entry.getUser()));
        }
        if (entry instanceof ServerOpListEntry op) {
            out.addProperty("level", op.permissions().level().id());
            out.addProperty("bypassesPlayerLimit", op.getBypassesPlayerLimit());
        }
        if (entry instanceof BanListEntry<?> ban) {
            out.addProperty("source", ban.getSource());
            out.addProperty("reason", ban.getReason());
            out.addProperty("forever", ban.getExpires() == null);
        }
        return out;
    }
}
