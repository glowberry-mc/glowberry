import java.lang.reflect.Method;
import java.util.ArrayList;
import java.util.HashMap;
import java.util.List;
import java.util.Map;
import net.minecraft.SharedConstants;
import net.minecraft.core.BlockPos;
import net.minecraft.core.HolderLookup;
import net.minecraft.core.registries.Registries;
import net.minecraft.data.registries.VanillaRegistries;
import net.minecraft.server.Bootstrap;
import net.minecraft.world.level.levelgen.NoiseGeneratorSettings;
import net.minecraft.world.level.levelgen.NoiseSpawnFinder;
import net.minecraft.world.level.levelgen.RandomState;
import net.minecraft.world.level.levelgen.SpawnTargetPoint;
import net.minecraft.world.level.levelgen.densityfunction.DensityBuffer;
import net.minecraft.world.level.levelgen.densityfunction.DensityFunction;
import net.minecraft.world.level.levelgen.densityfunction.DensitySampler;
import net.minecraft.world.level.levelgen.densityfunction.DensitySamplerSet;
import net.minecraft.world.level.levelgen.densityfunction.DensityVolume;
import net.minecraft.world.level.levelgen.densityfunction.SamplerContext;

/**
 * spawn in Glowberry's server: what it returns for a seed, which points it
 * samples, and how it scores a point under a climate we choose. Only inputs
 */
public final class SpawnProbe {
   /** A synthetic climate: the value of each density function at a point. */
   interface Climate {
      float at(String function, int x, int y, int z);
   }

   static final List<int[]> SAMPLED = new ArrayList<>();

   /**
    * Samplers for the spawn targets' density functions. Each records the points
    * asked for, then answers from `climate`, or from `real` when that is null.
    */
   static DensitySamplerSet samplers(List<SpawnTargetPoint> targets, DensitySamplerSet real, Climate climate) {
      Map<DensityFunction, String> names = new HashMap<>();
      for (SpawnTargetPoint target : targets) {
         for (var holder : target.parameters().keySet()) {
            names.put(holder.value(), holder.unwrapKey().map(k -> k.identifier().getPath()).orElse("?"));
         }
      }
      SamplerContext context = SamplerContext.builder().build();
      return function -> {
         String name = names.getOrDefault(function, "?");
         DensitySampler.Bound inner = real == null ? null : real.get(function);
         DensitySampler sampler = new DensitySampler() {
            @Override
            public void sampleVolume(SamplerContext c, DensityBuffer buffer, DensityVolume volume) {
               throw new UnsupportedOperationException();
            }

            @Override
            public float sampleValue(SamplerContext c, int x, int y, int z) {
               // Every target reads continentalness, so this logs each point once per target.
               if (name.endsWith("continents")) {
                  SAMPLED.add(new int[] {x, y, z});
               }
               return climate != null ? climate.at(name, x, y, z) : inner.sampleValue(x, y, z);
            }
         };
         return new DensitySampler.Bound(sampler, context);
      };
   }

   public static void main(String[] args) throws Exception {
      if (args.length < 2) {
         System.err.println("usage: SpawnProbe seeds <seed>... | trace <seed> | score <x,z>... <continents> <ridges>");
         System.exit(2);
      }
      SharedConstants.tryDetectVersion();
      Bootstrap.bootStrap();
      HolderLookup.Provider registries = VanillaRegistries.createWorldLookup();
      var noises = registries.lookupOrThrow(Registries.NOISE);
      NoiseGeneratorSettings settings = registries.lookupOrThrow(Registries.NOISE_SETTINGS)
         .getOrThrow(NoiseGeneratorSettings.OVERWORLD)
         .value();
      List<SpawnTargetPoint> targets = settings.spawnTarget();
      switch (args[0]) {
         // Where the search lands for each seed, before a column is picked.
         case "seeds" -> {
            for (int i = 1; i < args.length; i++) {
               long seed = Long.parseLong(args[i]);
               RandomState state = RandomState.createForTesting(noises, seed, settings);
               DensitySamplerSet real = state.samplersWithContext(SamplerContext.builder().build());
               BlockPos pos = NoiseSpawnFinder.findSpawnPosition(targets, real);
               System.out.println("seed " + seed + " " + pos.getX() + " " + pos.getY() + " " + pos.getZ());
            }
         }
         // Every point sampled for one seed, in order.
         case "trace" -> {
            long seed = Long.parseLong(args[1]);
            RandomState state = RandomState.createForTesting(noises, seed, settings);
            DensitySamplerSet real = state.samplersWithContext(SamplerContext.builder().build());
            BlockPos pos = NoiseSpawnFinder.findSpawnPosition(targets, samplers(targets, real, null));
            System.out.println("result " + pos.getX() + " " + pos.getY() + " " + pos.getZ());
            for (int[] p : SAMPLED) {
               System.out.println(p[0] + " " + p[1] + " " + p[2]);
            }
         }
         // The score of single positions under a uniform climate.
         case "score" -> {
            float continents = Float.parseFloat(args[args.length - 2]);
            float ridges = Float.parseFloat(args[args.length - 1]);
            Climate climate = (fn, x, y, z) -> fn.endsWith("continents") ? continents : fn.endsWith("ridges") ? ridges : 0f;
            DensitySamplerSet set = samplers(targets, null, climate);
            Method score = NoiseSpawnFinder.class.getDeclaredMethod(
               "getSpawnPositionAndFitness", DensitySamplerSet.class, List.class, int.class, int.class
            );
            score.setAccessible(true);
            for (int i = 1; i < args.length - 2; i++) {
               String[] xz = args[i].split(",");
               Object result = score.invoke(null, set, targets, Integer.parseInt(xz[0]), Integer.parseInt(xz[1]));
               System.out.println(args[i] + " -> " + result);
            }
         }
         default -> throw new IllegalArgumentException(args[0]);
      }
   }
}
