import com.mojang.authlib.GameProfileRepository;
import com.mojang.authlib.ProfileLookupCallback;
import com.google.gson.JsonParser;
import java.nio.file.*;
import java.util.*;
import net.minecraft.server.players.CachedUserNameToIdResolver;
import net.minecraft.server.players.NameAndId;

/** Exercise the public resolver without any network service. */
public class CacheProbe implements GameProfileRepository {
    static final Path file = Path.of("usercache.json");
    static final UUID first = new UUID(0, 1);

    public void findProfilesByNames(String[] names, ProfileLookupCallback callback) {
        throw new AssertionError();
    }

    public Optional<com.mojang.authlib.services.response.NameAndId> findProfileByName(String name) {
        System.out.println("repository " + name);
        return name.equalsIgnoreCase("Mint")
            ? Optional.of(new com.mojang.authlib.services.response.NameAndId(first, "Mint"))
            : Optional.empty();
    }

    static CachedUserNameToIdResolver open(boolean offline) {
        var cache = new CachedUserNameToIdResolver(new CacheProbe(), file.toFile());
        cache.resolveOfflineUsers(offline);
        return cache;
    }

    static void show(String label) throws Exception {
        System.out.println(label + " " + (Files.exists(file) ? Files.readString(file) : "absent"));
    }

    public static void main(String[] args) throws Exception {
        for (boolean offline : new boolean[]{false, true}) {
            System.out.println("offline " + offline);
            Files.deleteIfExists(file);
            var cache = open(offline);
            show("start");
            System.out.println(cache.get("mINT"));
            show("lookup");
            System.out.println(cache.get("Pear"));
            show("miss");
            cache.add(new NameAndId(first, "Mint"));
            cache.add(new NameAndId(new UUID(0, 2), "Lime"));
            show("added");
            System.out.println(cache.get("MINT"));
            show("hit");
            cache.save();
            show("saved");
            String good = Files.readString(file);
            cache.add(new NameAndId(first, "NewMint"));
            show("renamed");
            System.out.println("old " + cache.get("Mint"));
            cache.add(new NameAndId(new UUID(0, 3), "NewMint"));
            show("reused");
            System.out.println("old id " + cache.get(first));
            for (String input : List.of(good.replaceAll("20[0-9]{2}-", "2001-"),
                    good.replaceFirst("\\},", "},{},"),
                    good.replaceFirst("00000001", "xxxxxxxx"), "{")) {
                Files.writeString(file, input);
                cache = open(offline);
                show("loaded");
                System.out.println("id " + cache.get(first));
                System.out.println("name " + cache.get("Mint"));
                show("after lookup");
                cache.save();
                show("after save");
            }
        }
        // Online removal can only use what this resolver still knows.
        Files.writeString(file, """
            [{"uuid":"00000000-0000-0000-0000-000000000002","name":"Mint","expiresOn":"2001-01-01 00:00:00 +0000"},
             {"uuid":"00000000-0000-0000-0000-000000000003","name":"Pear","expiresOn":"2001-01-01 00:00:00 +0000"}]
            """);
        var online = open(false);
        System.out.println("expired online id " + online.get(new UUID(0, 3)));
        System.out.println("missing online id " + online.get(new UUID(0, 4)));
        System.out.println("expired online miss " + online.get("Pear"));
        System.out.println("expired online reassigned " + online.get("Mint"));
        Files.deleteIfExists(file);
        var cache = open(false);
        for (int i = 1; i <= 1002; i++)
            cache.add(new NameAndId(new UUID(0, i), "Test" + i));
        var rows = JsonParser.parseString(Files.readString(file)).getAsJsonArray();
        System.out.println(rows.size() + " " + rows.get(0) + " " + rows.get(rows.size()-1));
        System.out.println("oldest " + cache.get(new UUID(0, 1)));
        System.exit(0);
    }
}
