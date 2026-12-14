import com.mojang.authlib.GameProfile;
import io.netty.buffer.ByteBufUtil;
import io.netty.buffer.Unpooled;
import java.io.PrintWriter;
import java.nio.file.Path;
import java.util.Optional;
import java.util.UUID;
import net.minecraft.SharedConstants;
import net.minecraft.commands.CommandSource;
import net.minecraft.core.BlockPos;
import net.minecraft.core.Direction;
import net.minecraft.core.registries.Registries;
import net.minecraft.world.InteractionHand;
import net.minecraft.world.entity.Mob;
import net.minecraft.world.item.enchantment.Enchantments;
import net.minecraft.world.phys.AABB;
import net.minecraft.gametest.framework.GameTestServer;
import net.minecraft.network.Connection;
import net.minecraft.network.chat.Component;
import net.minecraft.network.chat.contents.TranslatableContents;
import net.minecraft.network.RegistryFriendlyByteBuf;
import net.minecraft.network.protocol.Packet;
import net.minecraft.network.protocol.PacketFlow;
import net.minecraft.network.protocol.game.*;
import net.minecraft.server.Bootstrap;
import net.minecraft.server.level.ClientInformation;
import net.minecraft.server.level.ServerLevel;
import net.minecraft.server.level.ServerPlayer;
import net.minecraft.server.network.CommonListenerCookie;
import net.minecraft.server.packs.repository.ServerPacksSource;
import net.minecraft.world.entity.EntitySpawnReason;
import net.minecraft.world.entity.EntityTypes;
import net.minecraft.world.entity.LightningBolt;
import net.minecraft.world.inventory.ContainerInput;
import net.minecraft.world.item.ItemStack;
import net.minecraft.world.item.Items;
import net.minecraft.world.level.GameType;
import net.minecraft.world.level.block.Blocks;
import net.minecraft.world.level.storage.LevelStorageSource;
import net.minecraft.world.phys.BlockHitResult;
import net.minecraft.world.phys.Vec3;

/** A real survival player, a recording connection and a second process on the same save. */
public final class AdvancementProbe {
    public static void main(String[] args) {
        try {
            SharedConstants.tryDetectVersion();
            Bootstrap.bootStrap();
            var storage = LevelStorageSource.createDefault(Path.of("worlds")).createAccess("probe");
            var packs = ServerPacksSource.createPackRepository(storage);
            var server = GameTestServer.create(Thread.currentThread(), storage, packs, Optional.empty(), false, 1);
            var initialise = GameTestServer.class.getDeclaredMethod("initServer");
            initialise.setAccessible(true);
            initialise.invoke(server);
            try (var out = new PrintWriter(args[0] + ".tsv")) {
                new AdvancementProbe(out, server.overworld()).run(args[0].equals("restart"));
            }
            server.close();
        } catch (Throwable failure) {
            failure.printStackTrace();
            System.exit(1);
        }
        System.exit(0);
    }

    private final PrintWriter out;
    private final ServerLevel world;
    private final ServerPlayer player;
    private String action = "join";

    private AdvancementProbe(PrintWriter out, ServerLevel world) {
        this.out = out;
        this.world = world;
        var server = world.getServer();
        var profile = new GameProfile(new UUID(0, 81), "Probe");
        player = new ServerPlayer(server, world, profile, ClientInformation.createDefault());
        var buffer = new RegistryFriendlyByteBuf(Unpooled.buffer(), world.registryAccess());
        var connection = new Connection(PacketFlow.SERVERBOUND) {
            @Override public <T extends net.minecraft.network.PacketListener> void setupInboundProtocol(
                net.minecraft.network.ProtocolInfo<T> protocol, T listener) {}
            @Override public void flushChannel() {}
            @Override public boolean isConnected() { return true; }
            @Override public void send(Packet<?> packet, io.netty.channel.ChannelFutureListener listener, boolean flush) {
                buffer.clear();
                if (packet instanceof ClientboundUpdateAdvancementsPacket update) {
                    ClientboundUpdateAdvancementsPacket.STREAM_CODEC.encode(buffer, update);
                    out.println(action + "\tupdate\t" + ByteBufUtil.hexDump(buffer));
                    for (var a : update.added()) {
                        var display = a.advancement().value().display();
                        out.printf("%s\tadd\t%s\t%s\t%s\t%b%n", action, a.advancement().id(), a.x(), a.y(),
                            display.isPresent() && display.get().showToast());
                    }
                    for (var id : update.removed()) out.println(action + "\tremove\t" + id);
                    update.progress().forEach((id, progress) ->
                        out.printf("%s\tprogress\t%s\t%b\t%b%n", action, id, progress.isDone(), update.showAdvancements()));
                } else if (packet instanceof ClientboundSelectAdvancementsTabPacket tab) {
                    out.println(action + "\ttab\t" + tab.getTab());
                } else if (packet instanceof ClientboundSystemChatPacket chat && !chat.overlay()) {
                    out.println(action + "\tchat\t" + chat.content().toString().replace("\n", " "));
                } else if (packet instanceof ClientboundRecipeBookAddPacket add) {
                    for (var entry : add.entries())
                        out.printf("%s\tbook\t%d\t%b%n", action, entry.contents().id().index(), entry.notification());
                }
            }
        };
        server.getPlayerList().placeNewPlayer(connection, player, CommonListenerCookie.createInitial(profile, false));
        player.setGameMode(GameType.SURVIVAL);
        player.connection.handleAcceptPlayerLoad(new ServerboundPlayerLoadedPacket());
    }

    private void command(String command) {
        var server = world.getServer();
        var source = server.createCommandSourceStack().withSource(new CommandSource() {
            public boolean acceptsSuccess() { return true; }
            public boolean acceptsFailure() { return true; }
            public boolean shouldInformAdmins() { return false; }
            public void sendSystemMessage(Component message) {
                if (message.getContents() instanceof TranslatableContents text
                        && text.getKey().startsWith("commands.advancement.")) {
                    var first = text.getArgs()[0];
                    out.printf("%s\tfeedback\t%s\t%s%n", action, text.getKey(), first instanceof Number ? first : "");
                }
            }
        });
        server.getCommands().performPrefixedCommand(source, command);
    }

    private void tick() {
        player.inventoryMenu.broadcastChanges();
        // The standalone player has no entity tick loop to advance its age.
        player.tickCount++;
        player.tick();
        player.doTick();
        out.flush();
    }

    private void biome(String name) {
        command("fillbiome 0 136 0 15 147 15 " + name);
        var id = world.getBiome(player.blockPosition()).unwrapKey().orElseThrow().identifier();
        out.println(action + "\tbiome\t" + id);
        for (int i = 0; i < 24; i++) tick();
    }

    private void tab(String step, String id) {
        action = step;
        var tabs = world.getServer().getAdvancements();
        player.connection.handleSeenAdvancements(id == null
            ? ServerboundSeenAdvancementsPacket.closedScreen()
            : ServerboundSeenAdvancementsPacket.openedTab(tabs.get(net.minecraft.resources.Identifier.parse(id))));
        tick();
    }

    private void crossbow(String test, Mob... targets) {
        action = test + "-load";
        player.getInventory().clearContent();
        player.setPos(8.5, 140, 2.5);
        player.setXRot(0);
        player.setYRot(0);
        player.setDeltaMovement(Vec3.ZERO);
        var bow = new ItemStack(Items.CROSSBOW);
        var registry = world.registryAccess().lookupOrThrow(Registries.ENCHANTMENT);
        boolean multi = test.equals("multishot");
        bow.enchant(registry.getOrThrow(multi ? Enchantments.MULTISHOT : Enchantments.PIERCING), multi ? 1 : 4);
        player.setItemInHand(InteractionHand.MAIN_HAND, bow);
        player.setItemInHand(InteractionHand.OFF_HAND, new ItemStack(Items.ARROW));
        player.gameMode.useItem(player, world, bow, InteractionHand.MAIN_HAND);
        for (int i = 0; i < 25; i++) player.doTick();
        player.releaseUsingItem();
        tick();
        action = test + "-fire";
        player.gameMode.useItem(player, world, bow, InteractionHand.MAIN_HAND);
        tick();
        action = test + "-hits";
        var arrows = world.getEntities(EntityTypes.ARROW, new AABB(0, 140, 0, 16, 144, 16), e -> true);
        if (arrows.size() != (multi ? 3 : 1)) throw new IllegalStateException("Unexpected arrow count");
        // Separate lanes for Multishot. Piercing sends one arrow down the whole row.
        for (int i = 0; i < targets.length; i++) {
            var mob = targets[i];
            mob.setPos(8.5 + (multi ? 2 * i : 0), 141, 4.5 + (multi ? 0 : 2 * i));
            mob.setHealth(1);
            world.addFreshEntity(mob);
        }
        for (int i = 0; i < arrows.size(); i++) {
            var arrow = arrows.get(i);
            arrow.setPos(8.5 + 2 * i, 141.3, 2.5);
            arrow.setDeltaMovement(0, 0, 3.15);
            for (int t = 0; t < 4 && !arrow.isRemoved(); t++) world.tickNonPassenger(arrow);
            arrow.discard();
        }
        for (var mob : targets) {
            if (mob.isAlive()) throw new IllegalStateException("Missed " + mob);
            mob.discard();
        }
        tick();
    }

    private void run(boolean restart) throws Exception {
        world.setChunkForced(0, 0, true);
        var poll = net.minecraft.server.MinecraftServer.class.getDeclaredMethod("pollTask");
        poll.setAccessible(true);
        long deadline = System.nanoTime() + 90_000_000_000L;
        while (!world.areEntitiesActuallyLoadedAndTicking(new net.minecraft.world.level.ChunkPos(0, 0))) {
            for (int i = 0; i < 256 && (boolean) poll.invoke(world.getServer()); i++) {}
            for (int i = 0; i < 64 && world.getChunkSource().pollTask(); i++) {}
            world.tick(() -> true);
            if (System.nanoTime() >= deadline) throw new IllegalStateException("Chunk never started ticking");
        }
        world.getServer().setDifficulty(net.minecraft.world.Difficulty.EASY, true);
        player.tickCount = 1;
        command("fill 0 139 0 15 139 15 stone");
        player.setPos(4.5, 140, 4.5);
        tick();
        action = "biome";
        biome("plains");
        action = "log";
        player.addItem(new ItemStack(Items.OAK_LOG));
        tick();
        if (!restart) {
            out.println("spyglass\tduration\t" + new ItemStack(Items.SPYGLASS).getUseDuration(player));
            tab("open-story", "minecraft:story/root");
            tab("close", null);
            tab("reopen-story", "minecraft:story/root");
            tab("open-adventure-invisible", "minecraft:adventure/root");
            tab("open-nonroot", "minecraft:story/mine_stone");
            action = "craft";
            player.getInventory().clearContent();
            for (int i = 1; i <= 4; i++) player.inventoryMenu.getSlot(i).set(new ItemStack(Items.OAK_PLANKS));
            player.inventoryMenu.clicked(0, 0, ContainerInput.QUICK_MOVE, player);
            tick();
            action = "kill";
            var zombie = EntityTypes.ZOMBIE.create(world, EntitySpawnReason.COMMAND);
            zombie.setPos(4, 140, 5);
            world.addFreshEntity(zombie);
            zombie.hurtServer(world, player.damageSources().playerAttack(player), 100);
            tick();
            zombie.discard();
            var spawn = EntitySpawnReason.COMMAND;
            crossbow("multishot", EntityTypes.PHANTOM.create(world, spawn), EntityTypes.PHANTOM.create(world, spawn),
                EntityTypes.PILLAGER.create(world, spawn));
            crossbow("piercing", EntityTypes.PHANTOM.create(world, spawn), EntityTypes.PHANTOM.create(world, spawn));
            crossbow("arbalistic", EntityTypes.COW.create(world, spawn), EntityTypes.PIG.create(world, spawn),
                EntityTypes.SHEEP.create(world, spawn), EntityTypes.ZOMBIE.create(world, spawn), EntityTypes.SKELETON.create(world, spawn));
            player.getInventory().clearContent();
            player.setPos(4.5, 140, 4.5);
            action = "desert";
            biome("desert");
            action = "sleep";
            player.setPos(4.5, 140, 4.5);
            command("time set midnight");
            world.updateSkyBrightness();

            var head = new BlockPos(5, 140, 4);
            var part = net.minecraft.world.level.block.state.properties.BlockStateProperties.BED_PART;
            var bed = Blocks.BED.red().defaultBlockState();
            world.setBlock(head, bed.setValue(part, net.minecraft.world.level.block.state.properties.BedPart.HEAD), net.minecraft.world.level.block.Block.UPDATE_SKIP_ALL_SIDEEFFECTS);
            world.setBlock(head.south(), bed, net.minecraft.world.level.block.Block.UPDATE_SKIP_ALL_SIDEEFFECTS);
            world.getBlockState(head).useWithoutItem(world, player,
                new BlockHitResult(Vec3.atCenterOf(head), Direction.UP, head, false));
            if (!player.isSleeping()) throw new IllegalStateException("Bed was refused");
            for (int t = 0; t < 105; t++) tick();
            player.stopSleepInBed(true, true);
            action = "lightning";
            player.setPos(1.5,140,7.5);
            command("gamerule minecraft:fire_spread_radius_around_player 0");
            var villager = EntityTypes.VILLAGER.create(world, EntitySpawnReason.COMMAND);
            villager.setPos(3, 140, 7);
            world.addFreshEntity(villager);
            var bolt = new LightningBolt(EntityTypes.LIGHTNING_BOLT, world);
            bolt.setPos(10.5, 140, 7.5);
            for (int i = 0; !bolt.isRemoved() && i < 100; i++) bolt.tick();
            tick();
            action = "channel";
            var direct = new LightningBolt(EntityTypes.LIGHTNING_BOLT, world);
            direct.setPos(villager.position());
            direct.setCause(player);
            for (int i = 0; !direct.isRemoved() && i < 100; i++) direct.tick();
            tick();
            tab("open-adventure", "minecraft:adventure/root");
            player.tickCount = 1;
            for (String scope : new String[]{"only story/mine_stone", "from story/iron_tools", "until story/smelt_iron",
                    "through story/obtain_armor", "only story/shiny_gear diamond_boots", "everything"}) {
                for (String verb : new String[]{"grant", "revoke"}) {
                    action = verb + " " + scope;
                    command("advancement " + verb + " Probe " + scope);
                    tick();
                }
            }
            tab("reopen-revoked", "minecraft:adventure/root");
            action = "restore";
            command("advancement grant Probe only story/root");
            command("recipe take Probe oak_planks");
            command("recipe give Probe oak_planks");
            tick();
            action = "take";
            command("recipe take Probe oak_planks");
            tick();
        }
        world.getServer().getPlayerList().remove(player);
    }
}
