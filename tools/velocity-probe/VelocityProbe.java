import io.netty.buffer.ByteBuf;
import io.netty.buffer.ByteBufUtil;
import io.netty.buffer.Unpooled;
import net.minecraft.world.phys.Vec3;

public final class VelocityProbe {
    public static void main(String[] args) {
        double minimum = 1.0 / 32_766;
        double[][] inputs = {
            {0.0, 0.0, 0.0},
            {Math.nextDown(minimum), 0.0, 0.0},
            {0.0, -minimum, 0.0},
            {0.125, -0.25, 0.5},
            {3.0, -1.5, 0.25},
            {Math.nextUp(3.0), -1.5, 0.25},
            {1025.0, -512.5, 0.0},
            {Double.MAX_VALUE, -Double.MAX_VALUE, 1.0},
            {Double.NaN, 0.5, -0.25},
            {Double.POSITIVE_INFINITY, Double.NEGATIVE_INFINITY, Double.NaN},
        };

        ByteBuf bytes = Unpooled.buffer();
        try {
            for (double[] input : inputs) {
                bytes.clear();
                Vec3.LP_STREAM_CODEC.encode(bytes, new Vec3(input[0], input[1], input[2]));
                System.out.printf("%s %s %s -> %s%n", input[0], input[1], input[2],
                    ByteBufUtil.hexDump(bytes));
            }
        } finally {
            bytes.release();
        }
    }
}
