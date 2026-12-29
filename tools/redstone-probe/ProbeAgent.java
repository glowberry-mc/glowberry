import java.lang.classfile.ClassFile;
import java.lang.classfile.ClassHierarchyResolver;
import java.lang.classfile.ClassTransform;
import java.lang.classfile.CodeBuilder;
import java.lang.classfile.CodeElement;
import java.lang.classfile.CodeTransform;
import java.lang.constant.ClassDesc;
import java.lang.constant.MethodTypeDesc;
import java.lang.instrument.ClassFileTransformer;
import java.lang.instrument.Instrumentation;
import java.security.ProtectionDomain;
import java.util.function.Consumer;

/**
 * Adds a call to the probe's recorder at the start of a few of Mojang's
 * methods. Both probes record block changes. The fire probe also sees
 * scheduled ticks, the redstone probe events and sounds, and for its command
 * layouts the ticks and commands. Only method names and signatures are
 * needed.
 */
public final class ProbeAgent {
    static final String OBJECT = "Ljava/lang/Object;";

    public static void premain(String arguments, Instrumentation instrumentation) {
        boolean fire = "fire".equals(arguments);
        var recorder = ClassDesc.of(fire ? "FireProbe" : "RedstoneProbe$Recorder");
        instrumentation.addTransformer(new ClassFileTransformer() {
            @Override
            public byte[] transform(ClassLoader loader, String name, Class<?> redefined,
                                    ProtectionDomain domain, byte[] bytes) {
                if (name == null) return null;
                try {
                    if ("wires".equals(arguments)) {
                        String redstone = "net/minecraft/world/level/redstone/";
                        String direction = "Lnet/minecraft/core/Direction;";
                        String orientation = "L" + redstone + "Orientation;";
                        if (name.equals(redstone + "ExperimentalRedstoneUtils"))
                            return hook(loader, bytes, "initialOrientation",
                                "(Lnet/minecraft/world/level/Level;" + direction + direction + ")" + orientation,
                                code -> code.aload(1).aload(2).invokestatic(recorder, "axes",
                                    MethodTypeDesc.ofDescriptor("(" + OBJECT + OBJECT + ")V")));
                        if (name.equals(redstone + "Orientation"))
                            return hook(loader, bytes, "random", "(Lnet/minecraft/util/RandomSource;)" + orientation,
                                code -> {}, code -> code.dup().aload(0).invokestatic(recorder, "roll",
                                    MethodTypeDesc.ofDescriptor("(" + OBJECT + OBJECT + ")V")));
                        if (name.equals(redstone + "CollectingNeighborUpdater"))
                            return hook(loader, bytes, "updateNeighborsAtExceptFromFacing",
                                "(Lnet/minecraft/core/BlockPos;Lnet/minecraft/world/level/block/Block;" + direction + orientation + ")V",
                                code -> code.aload(1).aload(2).aload(4).invokestatic(recorder, "fan",
                                    MethodTypeDesc.ofDescriptor("(" + OBJECT + OBJECT + OBJECT + ")V")));
                        if (name.equals("net/minecraft/world/level/redstone/NeighborUpdater"))
                            return hook(loader, bytes, "executeUpdate",
                                "(Lnet/minecraft/world/level/Level;Lnet/minecraft/world/level/block/state/BlockState;"
                                    + "Lnet/minecraft/core/BlockPos;Lnet/minecraft/world/level/block/Block;"
                                    + "Lnet/minecraft/world/level/redstone/Orientation;Z)V",
                                code -> code.aload(1).aload(2).aload(3).aload(4).invokestatic(recorder, "neighbour",
                                    MethodTypeDesc.ofDescriptor("(" + OBJECT + OBJECT + OBJECT + OBJECT + ")V")));
                        if (name.equals("net/minecraft/util/debug/LevelDebugSynchronizers")) {
                            String args = "(Lnet/minecraft/core/BlockPos;Lnet/minecraft/util/debug/DebugSubscription;";
                            byte[] next = hook(loader, bytes, "sendBlockValue", args + OBJECT + ")V",
                                code -> code.aload(1).aload(2).aload(3).invokestatic(recorder, "debug",
                                    MethodTypeDesc.ofDescriptor("(" + OBJECT + OBJECT + OBJECT + ")V")));
                            return hook(loader, next, "clearBlockValue", args + ")V",
                                code -> code.aload(1).aload(2).aconst_null().invokestatic(recorder, "debug",
                                    MethodTypeDesc.ofDescriptor("(" + OBJECT + OBJECT + OBJECT + ")V")));
                        }
                    }
                    return switch (name) {
                        case "net/minecraft/world/level/block/entity/HopperBlockEntity",
                             "net/minecraft/world/level/block/entity/AbstractFurnaceBlockEntity" -> {
                            if (fire) yield null;
                            boolean hopper = name.endsWith("/HopperBlockEntity");
                            String level = hopper ? "world/level/Level" : "server/level/ServerLevel";
                            yield hook(loader, bytes, hopper ? "pushItemsTick" : "serverTick",
                                "(Lnet/minecraft/" + level + ";Lnet/minecraft/core/BlockPos;"
                                    + "Lnet/minecraft/world/level/block/state/BlockState;L" + name + ";)V",
                                code -> code.aload(1).invokestatic(recorder, "ticker",
                                    MethodTypeDesc.ofDescriptor("(" + OBJECT + ")V")));
                        }
                        case "net/minecraft/world/level/chunk/LevelChunk" -> hook(loader, bytes, "setBlockState",
                            "(Lnet/minecraft/core/BlockPos;Lnet/minecraft/world/level/block/state/BlockState;I)"
                                + "Lnet/minecraft/world/level/block/state/BlockState;",
                            code -> code.aload(0).aload(1).aload(2).invokestatic(recorder, "set",
                                MethodTypeDesc.ofDescriptor("(" + OBJECT + OBJECT + OBJECT + ")V")));
                        case "net/minecraft/world/ticks/LevelTicks" -> hook(loader, bytes, "schedule",
                            "(Lnet/minecraft/world/ticks/ScheduledTick;)V",
                            code -> code.aload(0).aload(1).invokestatic(recorder, "schedule",
                                MethodTypeDesc.ofDescriptor("(" + OBJECT + OBJECT + ")V")));
                        case "net/minecraft/commands/Commands" -> fire ? null
                            : hook(loader, bytes, "performPrefixedCommand",
                                "(Lnet/minecraft/commands/CommandSourceStack;Ljava/lang/String;)V",
                                code -> code.aload(1).aload(2).invokestatic(recorder, "command",
                                    MethodTypeDesc.ofDescriptor("(" + OBJECT + OBJECT + ")V")));
                        case "net/minecraft/server/level/ServerLevel" -> {
                            if (fire) yield null;
                            byte[] next = hook(loader, bytes, "blockEvent",
                                "(Lnet/minecraft/core/BlockPos;Lnet/minecraft/world/level/block/Block;II)V",
                                code -> code.aload(1).aload(2).iload(3).iload(4).invokestatic(recorder, "blockEvent",
                                    MethodTypeDesc.ofDescriptor("(" + OBJECT + OBJECT + "II)V")));
                            next = hook(loader, next, "levelEvent",
                                "(Lnet/minecraft/world/entity/Entity;ILnet/minecraft/core/BlockPos;I)V",
                                code -> code.iload(2).aload(3).iload(4).invokestatic(recorder, "levelEvent",
                                    MethodTypeDesc.ofDescriptor("(I" + OBJECT + "I)V")));
                            next = hook(loader, next, "playSeededSound",
                                "(Lnet/minecraft/world/entity/Entity;DDDLnet/minecraft/core/Holder;"
                                    + "Lnet/minecraft/sounds/SoundSource;FFJ)V",
                                code -> code.dload(2).dload(4).dload(6).aload(8).fload(10).fload(11)
                                    .invokestatic(recorder, "sound",
                                        MethodTypeDesc.ofDescriptor("(DDD" + OBJECT + "FF)V")));
                            next = hook(loader, next, "addFreshEntity", "(Lnet/minecraft/world/entity/Entity;)Z",
                                code -> code.aload(1).invokestatic(recorder, "spawn",
                                    MethodTypeDesc.ofDescriptor("(" + OBJECT + ")V")));
                            yield hook(loader, next, "explode",
                                "(Lnet/minecraft/world/entity/Entity;Lnet/minecraft/world/damagesource/DamageSource;"
                                    + "Lnet/minecraft/world/level/ExplosionDamageCalculator;DDDFZ"
                                    + "Lnet/minecraft/world/level/Level$ExplosionInteraction;"
                                    + "Lnet/minecraft/core/particles/ParticleOptions;"
                                    + "Lnet/minecraft/core/particles/ParticleOptions;"
                                    + "Lnet/minecraft/util/random/WeightedList;Lnet/minecraft/core/Holder;)V",
                                code -> code.dload(4).dload(6).dload(8).fload(10).invokestatic(recorder, "explosion",
                                    MethodTypeDesc.ofDescriptor("(DDDF)V")));
                        }
                        default -> null;
                    };
                } catch (Throwable failure) {
                    failure.printStackTrace();
                    System.exit(2);
                    return null;
                }
            }
        });
    }

    static byte[] hook(ClassLoader loader, byte[] bytes, String method, String descriptor,
                       Consumer<CodeBuilder> prologue) {
        return hook(loader, bytes, method, descriptor, prologue, null);
    }

    static byte[] hook(ClassLoader loader, byte[] bytes, String method, String descriptor,
                       Consumer<CodeBuilder> prologue, Consumer<CodeBuilder> returned) {
        var resolver = ClassHierarchyResolver.ofResourceParsing(loader)
            .orElse(ClassHierarchyResolver.defaultResolver());
        var file = ClassFile.of(ClassFile.ClassHierarchyResolverOption.of(resolver));
        boolean[] found = {false};
        byte[] result = file.transformClass(file.parse(bytes), ClassTransform.transformingMethodBodies(
            candidate -> candidate.methodName().equalsString(method)
                && candidate.methodType().equalsString(descriptor),
            new CodeTransform() {
                @Override
                public void atStart(CodeBuilder code) {
                    found[0] = true;
                    prologue.accept(code);
                }

                @Override
                public void accept(CodeBuilder code, CodeElement element) {
                    if (returned != null && element instanceof java.lang.classfile.Instruction i
                        && i.opcode() == java.lang.classfile.Opcode.ARETURN) returned.accept(code);
                    code.with(element);
                }
            }));
        if (!found[0]) throw new IllegalStateException("no method " + method + descriptor);
        return result;
    }
}
