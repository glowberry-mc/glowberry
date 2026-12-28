/*
 * SPDX-License-Identifier: MIT
 *
 * Reads vanilla's registered data through the server API.
 */

import com.google.gson.Gson;
import java.io.IOException;
import java.nio.file.Files;
import java.nio.file.Path;
import java.util.ArrayList;
import java.util.LinkedHashMap;
import java.util.List;
import java.util.Map;
import java.util.Optional;
import java.util.stream.StreamSupport;
import net.minecraft.SharedConstants;
import net.minecraft.util.Util;
import net.minecraft.core.BlockPos;
import net.minecraft.core.Holder;
import net.minecraft.core.HolderGetter;
import net.minecraft.core.Registry;
import net.minecraft.core.RegistryAccess;
import net.minecraft.core.component.DataComponentInitializers;
import net.minecraft.core.registries.BuiltInRegistries;
import net.minecraft.core.registries.Registries;
import net.minecraft.data.registries.VanillaRegistries;
import net.minecraft.network.chat.Component;
import net.minecraft.resources.RegistryDataLoader;
import net.minecraft.server.Bootstrap;
import net.minecraft.server.packs.PackLocationInfo;
import net.minecraft.server.packs.PackType;
import net.minecraft.server.packs.PathPackResources;
import net.minecraft.server.packs.repository.PackSource;
import net.minecraft.server.packs.resources.MultiPackResourceManager;
import net.minecraft.sounds.SoundEvent;
import net.minecraft.tags.BlockTags;
import net.minecraft.tags.TagLoader;
import net.minecraft.world.entity.EntityTypes;
import net.minecraft.world.item.BlockItem;
import net.minecraft.world.level.EmptyBlockGetter;
import net.minecraft.world.level.NaturalSpawner;
import net.minecraft.world.level.block.Block;
import net.minecraft.world.level.block.Blocks;
import net.minecraft.world.level.block.EntityBlock;
import net.minecraft.world.level.block.FireBlock;
import net.minecraft.world.level.block.LiquidBlock;
import net.minecraft.world.level.block.PowderSnowBlock;
import net.minecraft.world.level.block.ScaffoldingBlock;
import net.minecraft.world.level.block.entity.BlockEntityType;
import net.minecraft.world.level.block.piston.MovingPistonBlock;
import net.minecraft.world.level.block.sounds.BlockSoundSet;
import net.minecraft.world.level.block.state.BlockState;
import net.minecraft.world.level.block.state.properties.NoteBlockInstrument;
import net.minecraft.world.level.levelgen.Heightmap;
import net.minecraft.world.level.pathfinder.PathComputationType;
import net.minecraft.world.phys.shapes.CollisionContext;
import net.minecraft.world.phys.shapes.VoxelShape;

public final class Extract {
    // Ids in each row let the Rust build validate the reports and extraction agree.
    record State(int id, int block, boolean dynamicShape, List<double[]> collision,
                 List<double[]> occlusion, int lightEmission, int lightBlock, boolean skylightDown,
                 boolean air, boolean canOcclude, boolean blocksMotion, boolean leaves,
                 boolean oceanFloor, boolean motionBlocking, boolean motionBlockingNoLeaves,
                 int fluid, int fluidAmount, boolean fluidFalling, boolean fluidSource,
                 boolean replaceable, boolean randomTicks, boolean correctTool,
                 boolean lightOcclusionShape, boolean landPassable, boolean solid,
                 boolean conductor, boolean signalSource, boolean analogOutput, int pushReaction,
                 int instrument, boolean spawnGround, boolean spawnSpace,
                 boolean spawnColumnBlocked, boolean suffocating, int mapColour, boolean sturdyTop,
                 List<double[]> outline) {}

    // What a note block plays, in the order of the state property's values.
    record Instrument(String name, int sound, boolean tunable, boolean worksAbove) {}

    record SoundGroup(float volume, float pitch, Integer breakSound, Integer stepSound,
                      Integer placeSound, Integer hitSound, Integer fallSound) {}

    record BlockData(int id, String name, float destroySpeed, float explosionResistance,
                     float friction, float speedFactor, float jumpFactor, int blockEntity,
                     int item, int soundGroup, int encouragement, int flammability, boolean lavaFuel,
                     double horizontalOffset, boolean offsetsCollision, boolean offsetsOutline) {}

    record ItemData(int id, String name, int maxStackSize, int block) {}

    record Data(List<State> states, List<BlockData> blocks, List<ItemData> items,
                List<SoundGroup> soundGroups, List<Instrument> instruments) {}

    public static void main(String[] args) throws IOException {
        Path generated = Path.of(args[0]);
        CharacterNames.write(generated);
        SharedConstants.tryDetectVersion();
        Bootstrap.bootStrap();

        // Use the generated pack so the heightmap predicates see the vanilla block tags.
        var pack = new PathPackResources(
            new PackLocationInfo("generated", Component.literal("Generated vanilla data"),
                                 PackSource.BUILT_IN, Optional.empty()), generated);
        try (var resources = new MultiPackResourceManager(PackType.SERVER_DATA, List.of(pack))) {
            var registries = RegistryAccess.fromRegistryOfRegistries(BuiltInRegistries.REGISTRY);
            TagLoader.loadTagsForExistingRegistries(resources, registries)
                .forEach(Registry.PendingTags::apply);
        }

        // Stack limits and some block entity constructors need bound item components.
        var worldLookup = VanillaRegistries.createWorldLookup();
        BuiltInRegistries.DATA_COMPONENT_INITIALIZERS.build(worldLookup)
            .forEach(DataComponentInitializers.PendingComponents::apply);

        var soundSets = worldLookup.lookupOrThrow(Registries.BLOCK_SOUND_SET);
        var states = Block.BLOCK_STATE_REGISTRY;
        Map<SoundGroup, Integer> soundGroupIds = new LinkedHashMap<>();
        List<SoundGroup> soundGroups = new ArrayList<>();
        var blocks = BuiltInRegistries.BLOCK.stream()
            .map(block -> Extract.block(block, soundSets, soundGroupIds, soundGroups))
            .toList();
        var data = new Data(
            StreamSupport.stream(states.spliterator(), false).map(Extract::state).toList(),
            blocks,
            BuiltInRegistries.ITEM.stream().map(item -> new ItemData(
                BuiltInRegistries.ITEM.getId(item), BuiltInRegistries.ITEM.getKey(item).toString(),
                item.getDefaultMaxStackSize(),
                item instanceof BlockItem blockItem ? BuiltInRegistries.BLOCK.getId(blockItem.getBlock()) : -1
            )).toList(),
            soundGroups,
            java.util.Arrays.stream(NoteBlockInstrument.values()).map(instrument -> new Instrument(
                instrument.getSerializedName(), soundEventId(instrument.getSoundEvent().value()),
                instrument.isTunable(), instrument.worksAboveNoteBlock())).toList());
        Path output = generated.resolve("glowberry/block_data.json");
        Files.createDirectories(output.getParent());
        try (var writer = Files.newBufferedWriter(output)) {
            new Gson().toJson(data, writer);
        }
        var categories = new LinkedHashMap<String, String>();
        for (var type : BuiltInRegistries.ENTITY_TYPE) {
            categories.put(BuiltInRegistries.ENTITY_TYPE.getKey(type).toString(),
                type.getCategory().getSerializedName());
        }
        try (var writer = Files.newBufferedWriter(generated.resolve("glowberry/entity_categories.json"))) {
            new Gson().toJson(categories, writer);
        }
        var syncedRegistries = RegistryDataLoader.SYNCHRONIZED_REGISTRIES.stream()
            .map(registry -> registry.key().identifier().toString())
            .toList();
        try (var writer = Files.newBufferedWriter(generated.resolve("glowberry/synced_registries.json"))) {
            new Gson().toJson(syncedRegistries, writer);
        }
        Util.shutdownExecutors();
    }

    private static State state(BlockState state) {
        var block = state.getBlock();
        var fluid = state.getFluidState();
        // Some collision overrides consult the entity even with a cacheable default shape.
        boolean dynamic = block.hasDynamicShape() || state.hasOffsetFunction()
            || block instanceof ScaffoldingBlock || block instanceof PowderSnowBlock
            || block instanceof LiquidBlock || block instanceof MovingPistonBlock;
        return new State(
            Block.getId(state), BuiltInRegistries.BLOCK.getId(block), dynamic,
            boxes(state.getCollisionShape(EmptyBlockGetter.INSTANCE, BlockPos.ZERO, CollisionContext.empty())),
            boxes(state.getOcclusionShape()), state.getLightEmission(), state.getLightDampening(),
            state.propagatesSkylightDown(), state.isAir(), state.canOcclude(),
            state.is(BlockTags.BLOCKS_MOTION), state.is(BlockTags.LEAVES),
            Heightmap.Types.OCEAN_FLOOR.isOpaque().test(state),
            Heightmap.Types.MOTION_BLOCKING.isOpaque().test(state),
            Heightmap.Types.MOTION_BLOCKING_NO_LEAVES.isOpaque().test(state),
            BuiltInRegistries.FLUID.getId(fluid.getType()), fluid.getAmount(),
            fluid.isFalling(), fluid.isSource(),
            state.canBeReplaced(), state.isRandomlyTicking(), state.requiresCorrectToolForDrops(),
            state.useShapeForLightOcclusion(), state.isPathfindable(PathComputationType.LAND), state.isSolid(),
            state.isRedstoneConductor(EmptyBlockGetter.INSTANCE, BlockPos.ZERO), state.isSignalSource(),
            state.hasAnalogOutputSignal(), state.getPistonPushReaction().ordinal(),
            state.instrument().ordinal(),
            state.isValidSpawn(EmptyBlockGetter.INSTANCE, BlockPos.ZERO, EntityTypes.ZOMBIE),
            NaturalSpawner.isValidEmptySpawnBlock(EmptyBlockGetter.INSTANCE, BlockPos.ZERO,
                state, fluid, EntityTypes.ZOMBIE),
            state.isRedstoneConductor(EmptyBlockGetter.INSTANCE, BlockPos.ZERO),
            state.isSuffocating(EmptyBlockGetter.INSTANCE, BlockPos.ZERO),
            state.getMapColor(EmptyBlockGetter.INSTANCE, BlockPos.ZERO).id,
            state.isFaceSturdy(EmptyBlockGetter.INSTANCE, BlockPos.ZERO, net.minecraft.core.Direction.UP),
            boxes(state.getShape(EmptyBlockGetter.INSTANCE, BlockPos.ZERO, CollisionContext.empty())));
    }

    private static List<double[]> boxes(VoxelShape shape) {
        return shape.toAabbs().stream()
            .map(box -> new double[] {box.minX, box.minY, box.minZ, box.maxX, box.maxY, box.maxZ})
            .toList();
    }

    // Vanilla registers fire odds at bootstrap. Query the two state lookups
    // on the dry default, then let the server exclude waterlogged states.
    private static int fireOdds(String lookup, BlockState state) {
        try {
            var method = FireBlock.class.getDeclaredMethod(lookup, BlockState.class);
            method.setAccessible(true);
            return (int) method.invoke(Blocks.FIRE, state);
        } catch (ReflectiveOperationException failure) {
            throw new IllegalStateException("Cannot read registered fire odds", failure);
        }
    }

    // A model offset need not move either shape (for example, short grass).
    private static boolean shifts(Block block, boolean collision) {
        var other = new BlockPos(7, 0, 9);
        for (var state : block.getStateDefinition().getPossibleStates()) {
            var level = EmptyBlockGetter.INSTANCE;
            var a = collision ? state.getCollisionShape(level, BlockPos.ZERO) : state.getShape(level, BlockPos.ZERO);
            var b = collision ? state.getCollisionShape(level, other) : state.getShape(level, other);
            if (!a.isEmpty() && !b.isEmpty() && a.bounds().minX != b.bounds().minX) return true;
        }
        return false;
    }

    private static BlockData block(Block block, HolderGetter<BlockSoundSet> soundSets,
                                   Map<SoundGroup, Integer> soundGroupIds, List<SoundGroup> soundGroups) {
        var state = block.defaultBlockState();
        var sounds = state.getSounds().map(soundSets::getOrThrow).map(Holder::value)
            .orElse(BlockSoundSet.EMPTY);
        int soundGroup = soundGroupId(sounds, soundGroupIds, soundGroups);
        // The origin samples the most negative offset on both horizontal axes.
        double limit = state.hasOffsetFunction() ? Math.abs(state.getOffset(BlockPos.ZERO).x) : 0;
        return new BlockData(
            BuiltInRegistries.BLOCK.getId(block), BuiltInRegistries.BLOCK.getKey(block).toString(),
            state.getDestroySpeed(EmptyBlockGetter.INSTANCE, BlockPos.ZERO), block.getExplosionResistance(),
            block.getFriction(), block.getSpeedFactor(), block.getJumpFactor(),
            blockEntityType(state), BuiltInRegistries.ITEM.getId(block.asItem()), soundGroup,
            fireOdds("getIgniteOdds", state), fireOdds("getBurnOdds", state), state.ignitedByLava(),
            limit, limit != 0 && shifts(block, true), limit != 0 && shifts(block, false));
    }

    private static int soundGroupId(BlockSoundSet sound, Map<SoundGroup, Integer> ids,
                                    List<SoundGroup> list) {
        var group = new SoundGroup(
            sound.volume(), sound.pitch(),
            optionalSoundId(sound.breakSound()), optionalSoundId(sound.stepSound()),
            optionalSoundId(sound.placeSound()), optionalSoundId(sound.hitSound()),
            optionalSoundId(sound.fallSound()));
        return ids.computeIfAbsent(group, g -> {
            int id = list.size();
            list.add(g);
            return id;
        });
    }

    private static Integer optionalSoundId(Optional<Holder<SoundEvent>> sound) {
        return sound.map(holder -> soundEventId(holder.value())).orElse(null);
    }

    private static int soundEventId(SoundEvent sound) {
        int id = BuiltInRegistries.SOUND_EVENT.getId(sound);
        if (id < 0) {
            throw new IllegalStateException("Unregistered sound event: " + sound.location());
        }
        return id;
    }

    private static int blockEntityType(BlockState state) {
        if (!(state.getBlock() instanceof EntityBlock factory)) {
            return -1;
        }
        var entity = factory.newBlockEntity(BlockPos.ZERO, state);
        if (entity != null) {
            return BuiltInRegistries.BLOCK_ENTITY_TYPE.getId(entity.getType());
        }
        // Moving pistons only create their entity as part of a piston move.
        BlockEntityType<?> type = BuiltInRegistries.BLOCK_ENTITY_TYPE.stream()
            .filter(candidate -> candidate.isValid(state)).reduce((first, second) -> {
                throw new IllegalStateException("Ambiguous block entity type for " + state);
            }).orElseThrow(() -> new IllegalStateException("No block entity type for " + state));
        return BuiltInRegistries.BLOCK_ENTITY_TYPE.getId(type);
    }
}
