import io.netty.buffer.ByteBufUtil;
import io.netty.buffer.Unpooled;
import java.nio.file.Path;
import java.util.Comparator;
import java.util.Optional;
import java.util.stream.StreamSupport;
import net.minecraft.SharedConstants;
import net.minecraft.server.Bootstrap;
import net.minecraft.core.BlockPos;
import net.minecraft.core.particles.ExplosionParticleInfo;
import net.minecraft.core.particles.ParticleTypes;
import net.minecraft.gametest.framework.GameTestServer;
import net.minecraft.nbt.CompoundTag;
import net.minecraft.network.RegistryFriendlyByteBuf;
import net.minecraft.network.protocol.game.ClientboundExplodePacket;
import net.minecraft.network.protocol.game.ClientboundSetEntityDataPacket;
import net.minecraft.server.level.ServerLevel;
import net.minecraft.server.packs.repository.ServerPacksSource;
import net.minecraft.sounds.SoundEvents;
import net.minecraft.util.ProblemReporter;
import net.minecraft.util.random.WeightedList;
import net.minecraft.world.entity.EntitySpawnReason;
import net.minecraft.world.entity.EntityTypes;
import net.minecraft.world.entity.ai.attributes.Attributes;
import net.minecraft.world.level.Explosion;
import net.minecraft.world.level.Level;
import net.minecraft.world.level.ServerExplosion;
import net.minecraft.world.level.block.Blocks;
import net.minecraft.world.level.block.state.properties.BlockStateProperties;
import net.minecraft.world.level.storage.LevelStorageSource;
import net.minecraft.world.level.storage.TagValueInput;
import net.minecraft.world.phys.Vec3;

/** Runs real blasts on a temporary game-test world with no network listener. */
public final class ExplosionProbe {
    public static void main(String[] args) {
        try {
            SharedConstants.tryDetectVersion();
            Bootstrap.bootStrap();
            var storage = LevelStorageSource.createDefault(Path.of("worlds")).createAccess("explosion");
            var packs = ServerPacksSource.createPackRepository(storage);
            var server = GameTestServer.create(Thread.currentThread(), storage, packs, Optional.empty(), false, 1);
            var initialise = GameTestServer.class.getDeclaredMethod("initServer");
            initialise.setAccessible(true);
            initialise.invoke(server);
            var world = server.overworld();
            crater(world, false, 3, 80);
            crater(world, false, 6, 112);
            crater(world, true, 3, 144);
            crater(world, true, 6, 176);
            damage(world);
            fluidShield(world);
            wire(world);
            server.close();
        } catch (Exception failure) {
            failure.printStackTrace();
            System.exit(1);
        }
        System.exit(0);
    }


    private static void crater(ServerLevel world, boolean stone, int power, int y) {
        var material = stone ? Blocks.STONE : Blocks.DIRT;
        var from = new BlockPos(-4, stone ? y - 7 : y - 1, -4);
        var to = new BlockPos(20, stone ? y + 7 : y - 1, 20);
        for (var pos : BlockPos.betweenClosed(from, to)) {
            world.setBlockAndUpdate(pos, material.defaultBlockState());
        }
        world.getRandom().setSeed(42);
        var blast = new ServerExplosion(world, null, null, null,
            new Vec3(8.5, y, 8.5), power, false, Explosion.BlockInteraction.DESTROY);
        int reached = blast.explode();
        var destroyed = StreamSupport.stream(BlockPos.betweenClosed(from, to).spliterator(), false)
            .filter(pos -> world.getBlockState(pos).isAir()).map(BlockPos::immutable)
            .sorted(Comparator.<BlockPos>comparingInt(BlockPos::getX).thenComparingInt(BlockPos::getY).thenComparingInt(BlockPos::getZ))
            .toList();
        long hash = 0xcbf29ce484222325L;
        for (var pos : destroyed) {
            for (int coordinate : new int[]{pos.getX(), pos.getY() - y, pos.getZ()}) {
                hash = (hash ^ Integer.toUnsignedLong(coordinate)) * 0x100000001b3L;
            }
        }
        System.out.printf("crater %s power %d reached %d destroyed %d hash %016x%n",
            stone ? "stone" : "ground", power, reached, destroyed.size(), hash);
    }

    private static void damage(ServerLevel world) {
        var centre = new Vec3(8.5, 208.0, 8.5);
        var pigs = new net.minecraft.world.entity.animal.pig.Pig[3];
        var offsets = new Vec3[]{new Vec3(-3, 0, 0), new Vec3(0, 0, -5), new Vec3(3, 0, 0)};
        for (int i = 0; i < pigs.length; i++) {
            var pig = EntityTypes.PIG.create(world, EntitySpawnReason.COMMAND);
            pig.getAttribute(Attributes.MAX_HEALTH).setBaseValue(100);
            pig.setHealth(100);
            pig.setPos(centre.add(offsets[i]));
            world.addFreshEntity(pig);
            pigs[i] = pig;
        }
        for (var pos : BlockPos.betweenClosed(new BlockPos(10, 207, 7), new BlockPos(10, 210, 9))) {
            world.setBlockAndUpdate(pos, Blocks.STONE.defaultBlockState());
        }
        world.explode(null, centre.x, centre.y, centre.z, 3, Level.ExplosionInteraction.NONE);
        for (var pig : pigs) {
            System.out.printf("pig %s exposure %.9f damage %.9f impulse %s%n", pig.position().subtract(centre),
                ServerExplosion.getSeenPercent(centre, pig), 100 - pig.getHealth(), pig.getDeltaMovement());
            pig.discard();
        }
    }

    private static void fluidShield(ServerLevel world) {
        var wet = new BlockPos(8, 240, 8);
        world.setBlockAndUpdate(wet, Blocks.OAK_SLAB.defaultBlockState().setValue(BlockStateProperties.WATERLOGGED, true));
        var dry = wet.offset(1, 0, 0);
        world.setBlockAndUpdate(dry, Blocks.OAK_SLAB.defaultBlockState());
        world.getRandom().setSeed(42);
        world.explode(null, 9.5, 240.6, 8.5, 6, Level.ExplosionInteraction.BLOCK);
        System.out.printf("waterlogged slab holds %s, dry slab breaks %s%n",
            world.getBlockState(wet).is(Blocks.OAK_SLAB), world.getBlockState(dry).isAir());
    }

    private static void wire(ServerLevel world) {
        var buffer = new RegistryFriendlyByteBuf(Unpooled.buffer(), world.registryAccess());
        var particles = WeightedList.<ExplosionParticleInfo>builder()
            .add(new ExplosionParticleInfo(ParticleTypes.POOF, 0.5f, 1.0f))
            .add(new ExplosionParticleInfo(ParticleTypes.SMOKE, 1.0f, 1.0f))
            .build();
        ClientboundExplodePacket.STREAM_CODEC.encode(buffer, new ClientboundExplodePacket(
            new Vec3(8.5, 80, 8.5), 3, 321, Optional.of(new Vec3(-0.25, 0.5, 0)),
            ParticleTypes.EXPLOSION_EMITTER, SoundEvents.GENERIC_EXPLODE, particles, true));
        System.out.println("explode packet " + ByteBufUtil.hexDump(buffer));
        buffer.clear();

        var creeper = EntityTypes.CREEPER.create(world, EntitySpawnReason.COMMAND);
        var nbt = new CompoundTag();
        nbt.putBoolean("powered", true);
        nbt.putBoolean("ignited", true);
        creeper.load(TagValueInput.create(ProblemReporter.DISCARDING, world.registryAccess(), nbt));
        creeper.setSwellDir(1);
        var data = creeper.getEntityData().getNonDefaultValues().stream()
            .filter(value -> value.id() >= 16 && value.id() <= 18).toList();
        ClientboundSetEntityDataPacket.STREAM_CODEC.encode(buffer, new ClientboundSetEntityDataPacket(7, data));
        System.out.println("creeper metadata " + ByteBufUtil.hexDump(buffer));
        buffer.release();
    }
}
