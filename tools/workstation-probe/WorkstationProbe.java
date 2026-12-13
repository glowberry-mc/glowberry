import com.mojang.authlib.GameProfile;
import io.netty.buffer.ByteBufUtil;
import io.netty.buffer.Unpooled;
import java.io.PrintWriter;
import java.nio.file.Path;
import java.util.Optional;
import java.util.UUID;
import net.minecraft.SharedConstants;
import net.minecraft.core.component.DataComponents;
import net.minecraft.core.registries.BuiltInRegistries;
import net.minecraft.core.registries.Registries;
import net.minecraft.gametest.framework.GameTestServer;
import net.minecraft.network.Connection;
import net.minecraft.network.RegistryFriendlyByteBuf;
import net.minecraft.network.chat.Component;
import net.minecraft.network.protocol.PacketFlow;
import net.minecraft.resources.Identifier;
import net.minecraft.server.Bootstrap;
import net.minecraft.server.level.ClientInformation;
import net.minecraft.server.level.ServerPlayer;
import net.minecraft.server.network.CommonListenerCookie;
import net.minecraft.server.network.ServerGamePacketListenerImpl;
import net.minecraft.server.packs.repository.ServerPacksSource;
import net.minecraft.world.inventory.AbstractContainerMenu;
import net.minecraft.world.inventory.LoomMenu;
import net.minecraft.world.inventory.SmithingMenu;
import net.minecraft.world.inventory.StonecutterMenu;
import net.minecraft.world.item.ItemStack;
import net.minecraft.world.item.Items;
import net.minecraft.world.item.crafting.RecipePropertySet;
import net.minecraft.world.item.crafting.SelectableRecipe;
import net.minecraft.world.item.crafting.StonecutterRecipe;
import net.minecraft.world.item.enchantment.Enchantments;
import net.minecraft.world.level.storage.LevelStorageSource;

/** Records results from the three vanilla menus without a network listener. */
public final class WorkstationProbe {
    public static void main(String[] args) {
        try {
            SharedConstants.tryDetectVersion();
            Bootstrap.bootStrap();
            var storage = LevelStorageSource.createDefault(Path.of("worlds")).createAccess("workstations");
            var packs = ServerPacksSource.createPackRepository(storage);
            var server = GameTestServer.create(Thread.currentThread(), storage, packs, Optional.empty(), false, 1);
            var initialise = GameTestServer.class.getDeclaredMethod("initServer");
            initialise.setAccessible(true);
            initialise.invoke(server);
            var world = server.overworld();
            var profile = new GameProfile(new UUID(0, 1), "StationProbe");
            var player = new ServerPlayer(server, world, profile, ClientInformation.createDefault());
            player.connection = new ServerGamePacketListenerImpl(server, new Connection(PacketFlow.SERVERBOUND), player,
                CommonListenerCookie.createInitial(profile, false));
            player.setGameMode(net.minecraft.world.level.GameType.SURVIVAL);
            try (var out = new PrintWriter("vanilla.tsv")) {
                var probe = new WorkstationProbe(out, player);
                probe.cuts();
                probe.smithing();
                probe.loom();
            }
            server.close();
        } catch (Exception failure) {
            failure.printStackTrace();
            System.exit(1);
        }
        System.exit(0);
    }

    private final PrintWriter out;
    private final ServerPlayer player;
    private final RegistryFriendlyByteBuf buffer;

    private WorkstationProbe(PrintWriter out, ServerPlayer player) {
        this.out = out;
        this.player = player;
        buffer = new RegistryFriendlyByteBuf(Unpooled.buffer(), player.registryAccess());
    }

    private String stack(ItemStack item) {
        buffer.clear();
        ItemStack.OPTIONAL_STREAM_CODEC.encode(buffer, item);
        return ByteBufUtil.hexDump(buffer);
    }

    private void cuts() {
        var recipes = player.level().getServer().getRecipeManager();
        buffer.clear();
        SelectableRecipe.SingleInputSet.<StonecutterRecipe>noRecipeCodec().encode(buffer, recipes.getSynchronizedStonecutterRecipes());
        out.println("display\t" + ByteBufUtil.hexDump(buffer));
        for (var key : java.util.List.of(RecipePropertySet.SMITHING_TEMPLATE, RecipePropertySet.SMITHING_BASE,
                RecipePropertySet.SMITHING_ADDITION)) {
            out.print("set\t" + key.identifier());
            for (var item : BuiltInRegistries.ITEM) {
                if (recipes.propertySet(key).test(new ItemStack(item))) out.print("\t" + BuiltInRegistries.ITEM.getId(item));
            }
            out.println();
        }
        var menu = new StonecutterMenu(1, player.getInventory());
        for (var item : BuiltInRegistries.ITEM) {
            if (item == Items.AIR) continue;
            var input = new ItemStack(item);
            menu.getSlot(0).set(input);
            if (!menu.hasInputItem()) continue;
            out.print("cut\t" + stack(input));
            for (int i = 0; i < menu.getVisibleRecipes().size(); i++) {
                menu.clickMenuButton(player, i);
                out.print("\t" + stack(menu.getSlot(1).getItem()));
            }
            out.println();
        }
    }

    private ItemStack result(AbstractContainerMenu menu, int button) {
        if (button >= 0) menu.clickMenuButton(player, button);
        var result = menu.getSlot(3).getItem().copy();
        out.printf("%s\t%d\t%s\t%s\t%s\t%s%n", menu instanceof LoomMenu ? "loom" : "smith",
            button, stack(menu.getSlot(0).getItem()), stack(menu.getSlot(1).getItem()),
            stack(menu.getSlot(2).getItem()), stack(result));
        return result;
    }

    private ItemStack combine(ItemStack template, ItemStack base, ItemStack material) {
        var menu = new SmithingMenu(1, player.getInventory());
        menu.getSlot(0).set(template);
        menu.getSlot(1).set(base);
        menu.getSlot(2).set(material);
        return result(menu, -1);
    }

    private void smithing() {
        var upgrade = new ItemStack(Items.NETHERITE_UPGRADE_SMITHING_TEMPLATE, 2);
        var sword = new ItemStack(Items.DIAMOND_SWORD);
        var netherite = new ItemStack(Items.NETHERITE_INGOT, 2);
        sword.setDamageValue(137);
        sword.set(DataComponents.CUSTOM_NAME, Component.literal("Keeper"));
        sword.set(DataComponents.REPAIR_COST, 3);
        sword.enchant(player.registryAccess().lookupOrThrow(Registries.ENCHANTMENT)
            .getOrThrow(Enchantments.SHARPNESS), 4);
        combine(upgrade, sword, netherite);
        combine(ItemStack.EMPTY, sword, netherite);
        combine(upgrade, sword, new ItemStack(Items.GOLD_INGOT));
        combine(upgrade, new ItemStack(Items.IRON_SWORD), netherite);
        var coast = new ItemStack(Items.COAST_ARMOR_TRIM_SMITHING_TEMPLATE);
        var armour = new ItemStack(Items.DIAMOND_CHESTPLATE);
        armour.setDamageValue(47);
        var gold = new ItemStack(Items.GOLD_INGOT);
        var trimmed = combine(coast, armour, gold);
        combine(coast, trimmed, gold);
        combine(coast, trimmed, new ItemStack(Items.RESIN_BRICK));
        combine(new ItemStack(Items.SENTRY_ARMOR_TRIM_SMITHING_TEMPLATE), trimmed, gold);
        combine(upgrade, trimmed, netherite);
        combine(coast, armour, new ItemStack(Items.STICK));
        combine(coast, sword, gold);
    }

    private static ItemStack item(String name, int count) {
        return new ItemStack(BuiltInRegistries.ITEM.getValue(Identifier.parse(name)), count);
    }

    private void loom() {
        var banner = item("minecraft:white_banner", 3);
        banner.set(DataComponents.CUSTOM_NAME, Component.literal("Flag"));
        var dye = item("minecraft:red_dye", 2);
        var menu = new LoomMenu(1, player.getInventory());
        menu.getSlot(0).set(banner);
        menu.getSlot(1).set(dye);
        result(menu, -1);
        for (int i = 0; i < menu.getSelectablePatterns().size(); i++) result(menu, i);
        for (var item : BuiltInRegistries.ITEM) {
            var pattern = new ItemStack(item);
            if (!menu.getSlot(2).mayPlace(pattern)) continue;
            menu.getSlot(2).set(pattern);
            result(menu, -1);
        }
        for (int i = 0; i < 7; i++) {
            menu = new LoomMenu(1, player.getInventory());
            menu.getSlot(0).set(banner);
            menu.getSlot(1).set(item("minecraft:blue_dye", 1));
            menu.getSlot(2).set(new ItemStack(Items.CREEPER_BANNER_PATTERN));
            banner = result(menu, -1);
        }
    }
}
