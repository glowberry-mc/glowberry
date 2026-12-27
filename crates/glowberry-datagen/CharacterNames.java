// SPDX-License-Identifier: MIT
// Build the reverse lookup from the same JDK used for the vanilla probes.
// Names ending in their own hexadecimal code point form contiguous ranges.
import java.io.ByteArrayOutputStream;
import java.io.IOException;
import java.nio.charset.StandardCharsets;
import java.nio.file.Files;
import java.nio.file.Path;
import java.util.Locale;
import java.util.TreeMap;
import java.util.zip.DeflaterOutputStream;

class CharacterNames {
    public static void main(String[] args) throws IOException {
        write(Path.of(args[0]));
    }

    static void write(Path generated) throws IOException {
        var out = Files.createDirectories(generated.resolve("glowberry"));
        var names = new TreeMap<String, Integer>();
        var index = new StringBuilder();
        int start = 0, end = -1;
        String range = null;
        for (int code = 0; code <= Character.MAX_CODE_POINT; code++) {
            if (code >= 0xd800 && code <= 0xdfff) continue;
            String name = Character.getName(code);
            if (name == null) continue;
            String suffix = " " + Integer.toHexString(code).toUpperCase(Locale.ROOT);
            if (name.endsWith(suffix)) {
                String prefix = name.substring(0, name.length() - suffix.length());
                if (code != end + 1 || !prefix.equals(range)) {
                    if (range != null) index.append(String.format(Locale.ROOT, "R\t%d\t%d\t%s\n", start, end, range));
                    range = prefix;
                    start = code;
                }
                end = code;
            } else {
                names.put(name, code);
            }
        }
        index.append(String.format(Locale.ROOT, "R\t%d\t%d\t%s\n", start, end, range));
        var bytes = new ByteArrayOutputStream();
        var entries = names.entrySet().iterator();
        while (entries.hasNext()) {
            int offset = bytes.size();
            String first = null;
            try (var page = new DeflaterOutputStream(bytes)) {
                for (int n = 0; n < 256 && entries.hasNext(); n++) {
                    var entry = entries.next();
                    if (n == 0) first = entry.getKey();
                    page.write((entry.getKey() + "\t" + Integer.toHexString(entry.getValue()) + "\n")
                            .getBytes(StandardCharsets.US_ASCII));
                }
            }
            index.append(String.format(Locale.ROOT, "P\t%d\t%d\t%s\n", offset, bytes.size(), first));
        }
        Files.write(out.resolve("character_names.z"), bytes.toByteArray());
        Files.writeString(out.resolve("character_names.tsv"), index);
    }
}
