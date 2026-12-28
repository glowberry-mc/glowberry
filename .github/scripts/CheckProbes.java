import java.nio.file.Path;
import javax.tools.ToolProvider;

// Keep each probe's source path and output isolated, as in tools/run-java.sh.
// Reuse the JVM so it only has to load and warm up javac once.
class CheckProbes {
    public static void main(String[] args) {
        var compiler = ToolProvider.getSystemJavaCompiler();
        for (int i = 1; i < args.length; i++) {
            var source = Path.of(args[i]);
            var name = source.getFileName().toString().replaceFirst("\\.java$", "");
            int status = compiler.run(null, null, null, "-nowarn", "-cp", args[0],
                    "-sourcepath", source.getParent() + java.io.File.pathSeparator + source.getParent().resolveSibling("probe-common"),
                    "-d", "target/tools-check/" + name, source.toString());
            if (status != 0) System.exit(status);
        }
    }
}
