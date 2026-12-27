import com.mojang.authlib.GameProfile;
import io.netty.buffer.ByteBufUtil;
import io.netty.buffer.Unpooled;
import java.io.PrintWriter;
import java.nio.file.Path;
import java.util.List;
import java.util.Optional;
import java.util.UUID;
import net.minecraft.SharedConstants;
import net.minecraft.core.component.DataComponents;
import net.minecraft.core.registries.BuiltInRegistries;
import net.minecraft.core.registries.Registries;
import net.minecraft.gametest.framework.GameTestServer;
import net.minecraft.nbt.NbtOps;
import net.minecraft.network.Connection;
import net.minecraft.network.RegistryFriendlyByteBuf;
import net.minecraft.network.chat.Component;
import net.minecraft.network.protocol.PacketFlow;
import net.minecraft.resources.Identifier;
import net.minecraft.server.Bootstrap;
import net.minecraft.server.level.ClientInformation;
import net.minecraft.server.level.ServerPlayer;
import net.minecraft.server.network.CommonListenerCookie;
import net.minecraft.server.network.Filterable;
import net.minecraft.server.network.ServerGamePacketListenerImpl;
import net.minecraft.server.packs.repository.ServerPacksSource;
import net.minecraft.world.inventory.AbstractContainerMenu;
import net.minecraft.world.inventory.AbstractCraftingMenu;
import net.minecraft.world.inventory.ContainerInput;
import net.minecraft.world.inventory.ContainerLevelAccess;
import net.minecraft.world.inventory.CraftingMenu;
import net.minecraft.world.inventory.LoomMenu;
import net.minecraft.world.inventory.SmithingMenu;
import net.minecraft.world.inventory.StonecutterMenu;
import net.minecraft.world.item.ItemStack;
import net.minecraft.world.item.Items;
import net.minecraft.world.item.MapItem;
import net.minecraft.world.item.alchemy.PotionContents;
import net.minecraft.world.item.component.BundleContents;
import net.minecraft.world.item.component.DyedItemColor;
import net.minecraft.world.item.component.ItemContainerContents;
import net.minecraft.world.item.component.WrittenBookContent;
import net.minecraft.world.item.crafting.RecipePropertySet;
import net.minecraft.world.item.crafting.SelectableRecipe;
import net.minecraft.world.item.crafting.StonecutterRecipe;
import net.minecraft.world.item.enchantment.Enchantments;
import net.minecraft.world.level.storage.LevelStorageSource;

/** Records results from vanilla menus without a network listener. */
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
            // Map allocations are part of the crafting replay's saved world.
            if (args.length > 0 && args[0].equals("clicks")) {
                try (var out = new PrintWriter("clicks.tsv")) {
                    new WorkstationProbe(out, player).clicks();
                }
            } else {
                try (var out = new PrintWriter("vanilla.tsv")) {
                    var probe = new WorkstationProbe(out, player);
                    probe.cuts();
                    probe.smithing();
                    probe.loom();
                }
                try (var out = new PrintWriter("crafting.tsv")) {
                    new WorkstationProbe(out, player).crafting();
                }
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

    private AbstractCraftingMenu grid(int size) {
        player.getInventory().clearContent();
        var menu = size == 2 ? player.inventoryMenu : new CraftingMenu(1, player.getInventory(),
            ContainerLevelAccess.create(player.level(), player.blockPosition()));
        menu.setCarried(ItemStack.EMPTY);
        for (var slot : menu.getInputGridSlots()) slot.set(ItemStack.EMPTY);
        return menu;
    }

    private String cells(AbstractCraftingMenu menu) {
        return menu.getInputGridSlots().stream().map(slot -> stack(slot.getItem()))
            .collect(java.util.stream.Collectors.joining(","));
    }

    private static ItemStack named(String id) {
        var result = item(id, 1);
        result.set(DataComponents.CUSTOM_NAME, Component.literal("Keeper"));
        return result;
    }

    private static ItemStack ingredient(Object value) {
        if (value instanceof ItemStack s) return s.copy();
        return value.equals("") ? ItemStack.EMPTY : item((String)value, 1);
    }

    private ItemStack craft(int size, boolean shift, Object... input) {
        var menu = grid(size);
        for (int i = 0; i < input.length; i++) menu.getSlot(i + 1).set(ingredient(input[i]));
        var preview = menu.getSlot(0).getItem().copy();
        out.printf("craft\t%d\t%b\t%s\t%s", size, shift, cells(menu), stack(preview));
        menu.clicked(0, 0, shift ? ContainerInput.QUICK_MOVE : ContainerInput.PICKUP, player);
        out.printf("\t%s\t%s", cells(menu), stack(menu.getCarried()));
        for (int i = 0; i < 36; i++) {
            var s = player.getInventory().getItem(i);
            if (!s.isEmpty()) out.printf("\t%d=%s", i, stack(s));
        }
        out.println();
        if (!preview.isEmpty()) {
            var ops = player.registryAccess().createSerializationContext(NbtOps.INSTANCE);
            out.print("saved\t" + stack(preview) + "\t");
            buffer.clear();
            buffer.writeNbt(ItemStack.CODEC.encodeStart(ops, preview).getOrThrow());
            out.println(ByteBufUtil.hexDump(buffer));
        }
        return preview;
    }

    private ItemStack both(Object... input) {
        craft(2, false, input);
        return craft(3, true, input);
    }

    private void ring(Object centre, String edge) {
        craft(3, false, edge, edge, edge, edge, centre, edge, edge, edge, edge);
        craft(3, true, centre, edge, edge, edge, edge, edge, edge, edge, edge);
        craft(2, false, centre, edge, edge, edge);
    }

    private void place(String name, int size, boolean shift, Object... stock) {
        var menu = grid(size);
        var recipes = player.level().getServer().getRecipeManager();
        var recipe = recipes.getRecipes().stream()
            .filter(r -> r.id().identifier().getPath().equals(name)).findFirst().orElseThrow();
        out.printf("place\t%s\t%d\t%b", recipe.id().identifier(), size, shift);
        for (int i = 0; i < stock.length; i++) {
            var s = ingredient(stock[i]);
            player.getInventory().setItem(i, s);
            out.print("\t" + stack(s));
        }
        var status = menu.handlePlacement(shift, false, recipe, player.level(), player.getInventory());
        out.printf("\t%s\t%s\t%s%n", status, cells(menu), stack(menu.getSlot(0).getItem()));
    }

    private void clicks() {
        var inventory = player.getInventory();
        for (int size : List.of(2, 3)) {
            for (String recipe : List.of("logs", "sticks", "cake")) {
                if (recipe.equals("cake") && size == 2) continue;
                var menu = grid(size);
                if (recipe.equals("logs")) menu.getSlot(1).set(item("oak_log", 3));
                if (recipe.equals("sticks")) {
                    menu.getSlot(1).set(item("oak_planks", 3));
                    menu.getSlot(1 + size).set(item("oak_planks", 2));
                }
                if (recipe.equals("cake")) {
                    int slot = 1;
                    for (String name : List.of("milk_bucket", "milk_bucket", "milk_bucket", "sugar", "egg", "sugar", "wheat", "wheat", "wheat"))
                        menu.getSlot(slot++).set(item(name, 1));
                }
                out.printf("grid %d %s %s ", size, cells(menu), stack(menu.getSlot(0).getItem()));
                menu.clicked(0, 1, ContainerInput.THROW, player);
                out.printf("%s %s%n", cells(menu), stack(menu.getSlot(0).getItem()));
            }
        }
        inventory.clearContent();
        var grind = new net.minecraft.world.inventory.GrindstoneMenu(1, inventory);
        for (int occupied = 0; occupied <= 2; occupied++) {
            if (occupied > 0) grind.getSlot(occupied - 1).set(item("iron_axe", 1));
            inventory.clearContent();
            inventory.setItem(0, item("stone", 12));
            grind.clicked(30, 0, ContainerInput.QUICK_MOVE, player);
            out.printf("grind %d %d%n", occupied, inventory.getItem(0).getCount());
        }
        inventory.clearContent();
        for (int start : List.of(1, 59, 62)) {
            var furnace = new net.minecraft.world.inventory.FurnaceMenu(1, inventory);
            furnace.getSlot(2).set(item("iron_ingot", 5));
            furnace.setCarried(item("iron_ingot", start));
            furnace.clicked(3, 0, ContainerInput.PICKUP_ALL, player);
            out.printf("furnace %d %d %d%n", start, furnace.getCarried().getCount(), furnace.getSlot(2).getItem().getCount());
        }
        var cutter = new StonecutterMenu(1, inventory);
        cutter.getSlot(0).set(item("stone", 3));
        cutter.clickMenuButton(player, 0);
        cutter.clicked(1, 1, ContainerInput.THROW, player);
        out.printf("cut %d%n", cutter.getSlot(0).getItem().getCount());

        var loom = new LoomMenu(1, inventory);
        loom.getSlot(0).set(item("white_banner", 3));
        loom.getSlot(1).set(item("red_dye", 2));
        loom.clickMenuButton(player, 0);
        throwResult("loom", loom, 3);

        var smith = new SmithingMenu(1, inventory);
        smith.getSlot(0).set(item("netherite_upgrade_smithing_template", 3));
        smith.getSlot(1).set(item("diamond_sword", 1));
        smith.getSlot(2).set(item("netherite_ingot", 2));
        throwResult("smith", smith, 3);

        var access = ContainerLevelAccess.create(player.level(), player.blockPosition());
        var maps = new net.minecraft.world.inventory.CartographyTableMenu(1, inventory, access);
        maps.getSlot(0).set(MapItem.create(player.level(), 0, 0, (byte)1, true, false).copyWithCount(3));
        maps.getSlot(1).set(item("map", 2));
        throwResult("map", maps, 2);
        maps.getSlot(0).set(MapItem.create(player.level(), 0, 0, (byte)0, true, false).copyWithCount(3));
        maps.getSlot(1).set(item("paper", 2));
        throwResult("extend", maps, 2);

        var repair = new net.minecraft.world.inventory.GrindstoneMenu(1, inventory, access);
        var sword = item("iron_sword", 1);
        sword.enchant(player.registryAccess().lookupOrThrow(Registries.ENCHANTMENT).getOrThrow(Enchantments.SHARPNESS), 1);
        repair.getSlot(0).set(sword);
        throwResult("repair", repair, 2);

        var anvil = new net.minecraft.world.inventory.AnvilMenu(1, inventory, access);
        player.giveExperienceLevels(30);
        anvil.getSlot(0).set(item("stone", 3));
        anvil.setItemName("Named");
        throwResult("anvil", anvil, 2);

        var villager = net.minecraft.world.entity.EntityTypes.VILLAGER.create(player.level(), net.minecraft.world.entity.EntitySpawnReason.COMMAND);
        villager.getOffers().clear();
        villager.getOffers().add(new net.minecraft.world.item.trading.MerchantOffer(
            new net.minecraft.world.item.trading.ItemCost(Items.EMERALD, 1), item("bread", 6), 2, 1, 0.05f));
        villager.setTradingPlayer(player);
        var trade = new net.minecraft.world.inventory.MerchantMenu(1, inventory, villager);
        trade.getSlot(0).set(item("emerald", 3));
        trade.slotsChanged(null);
        throwResult("trade", trade, 2);
    }

    private void throwResult(String name, AbstractContainerMenu menu, int result) {
        if (menu.getSlot(result).getItem().isEmpty()) throw new IllegalStateException(name);
        out.print(name);
        for (int i = 0; i <= result; i++) out.print(" " + stack(menu.getSlot(i).getItem()));
        menu.clicked(result, 1, ContainerInput.THROW, player);
        for (int i = 0; i <= result; i++) out.print(" " + menu.getSlot(i).getItem().getCount());
        out.println();
    }

    private void crafting() {
        var recipes = player.level().getServer().getRecipeManager();
        for (var recipe : recipes.getRecipes()) {
            var kind = BuiltInRegistries.RECIPE_SERIALIZER.getKey(recipe.value().getSerializer()).getPath();
            if (!kind.startsWith("crafting_") || kind.equals("crafting_shaped") || kind.equals("crafting_shapeless")) continue;
            out.print("book\t" + recipe.id().identifier());
            recipes.listDisplaysForRecipe(recipe.id(), display -> {
                buffer.clear();
                net.minecraft.world.item.crafting.display.RecipeDisplayEntry.STREAM_CODEC.encode(buffer, display);
                out.print("\t" + ByteBufUtil.hexDump(buffer));
            });
            out.println();
        }
        for (var colour : net.minecraft.world.item.DyeColor.values()) {
            var dye = colour.getName() + "_dye";
            both("gunpowder", dye);
            both("leather_boots", dye);
            var box = named("shulker_box");
            box.set(DataComponents.CONTAINER, ItemContainerContents.fromItems(List.of(item("diamond", 5))));
            both(dye, box);
            var bundle = named("bundle");
            bundle.set(DataComponents.BUNDLE_CONTENTS, BundleContents.EMPTY.copyWithContents(
                java.util.stream.Stream.of(item("gold_ingot", 3))));
            both(bundle, dye);
            var banner = named(colour.getName() + "_banner");
            var loom = new LoomMenu(1, player.getInventory());
            loom.getSlot(0).set(banner);
            loom.getSlot(1).set(item("red_dye", 1));
            loom.clickMenuButton(player, 0);
            var woven = loom.getSlot(3).getItem().copy();
            both(woven, item(colour.getName() + "_banner", 2));
            both(woven, named("shield"));
            if (colour.getId() == 0) {
                both(banner, banner);
                both(woven, woven);
                both(woven, "red_banner");
                both(woven, "shield", "stick");
                both(woven, both(banner, "shield"));
                both(woven, both(woven, "shield"));
                both("white_bundle", dye);
                both("white_shulker_box", dye);
                craft(2, true, woven, item("white_banner", 3));
            }
        }
        for (var target : List.of("leather_boots", "leather_chestplate", "leather_helmet",
                "leather_horse_armor", "leather_leggings", "wolf_armor")) {
            var armour = named(target);
            armour.setDamageValue(5);
            armour.set(DataComponents.DYED_COLOR, new DyedItemColor(0x775533));
            both("blue_dye", "", armour, "red_dye");
            both(armour, armour, "blue_dye");
            place(target + "_dyed", 2, false, target, "blue_dye");
            place(target + "_dyed", 3, true, target, item("red_dye", 4));
        }
        var noDye = item("red_dye", 1);
        noDye.remove(DataComponents.DYE);
        both("leather_boots", noDye);
        both("gunpowder", noDye);
        both("leather_boots", "red_dye", "paper");
        var potion = named("lingering_potion");
        potion.set(DataComponents.POTION_CONTENTS, new PotionContents(net.minecraft.world.item.alchemy.Potions.POISON));
        potion.set(DataComponents.POTION_DURATION_SCALE, 0.75f);
        ring(potion, "arrow");
        ring("lingering_potion", "arrow");
        ring("potion", "arrow");
        place("tipped_arrow", 3, false, item("arrow", 8), "lingering_potion");
        craft(3, false, "", named("angler_pottery_sherd"), "", "brick", "", "archer_pottery_sherd", "", "arms_up_pottery_sherd");
        craft(3, true, "", "brick", "", "brick", "", "brick", "", "brick");
        both("brick", "brick", "brick", "brick");
        craft(3, false, "", "brick", "", "brick", "brick", "", "", "brick");
        for (int i = 0; i <= 2; i++) {
            var book = named("written_book");
            book.set(DataComponents.WRITTEN_BOOK_CONTENT, new WrittenBookContent(Filterable.passThrough("Story"),
                "Writer", i, List.of(Filterable.passThrough(Component.literal("Once"))), true));
            both("writable_book", "", book, "writable_book");
            both(book, book, "writable_book");
            both(book, "book");
        }
        both("written_book", "writable_book");
        var axe = named("iron_axe");
        var second = item("iron_axe", 1);
        axe.setDamageValue(213);
        second.setDamageValue(200);
        var enchants = player.registryAccess().lookupOrThrow(Registries.ENCHANTMENT);
        axe.enchant(enchants.getOrThrow(Enchantments.EFFICIENCY), 2);
        second.enchant(enchants.getOrThrow(Enchantments.VANISHING_CURSE), 1);
        both(axe, second);
        both(axe, "iron_pickaxe");
        both(axe, "iron_axe");
        both("iron_axe", "iron_axe");
        second.set(DataComponents.MAX_DAMAGE, 400);
        both(axe, second);
        both(second, axe);
        axe.remove(DataComponents.DAMAGE);
        both(second, axe);
        var map = MapItem.create(player.level(), 163, -346, (byte)1, true, false);
        map.set(DataComponents.CUSTOM_NAME, Component.literal("Home"));
        ring(map, "paper");
        ring(MapItem.create(player.level(), 0, 0, (byte)4, true, false), "paper");
        craft(3, true, "paper", "paper", "paper", "paper", map, "paper", "paper", "paper", "paper");
        ring("filled_map", "paper");
        var unknown = item("filled_map", 1);
        unknown.set(DataComponents.MAP_ID, new net.minecraft.world.level.saveddata.maps.MapId(234));
        ring(unknown, "paper");
        both(map, "map", "map");
        both("map", "filled_map");
        both("map", "ocean_monument_map");
        both(map, map, "map");
        craft(3, true, map, "map", "map", "map", "map", "map", "map", "map", "map");
        for (int size : List.of(2, 3)) {
            place("map_cloning", size, false, unknown, "map");
            place("map_cloning", size, true, unknown, item("map", 8));
            place("blue_bundle", size, false, "bundle", "blue_dye");
            place("red_shulker_box", size, true, "shulker_box", "red_dye");
        }
        for (var shape : List.of("feather", "gold_nugget", "creeper_head", "fire_charge")) {
            var star = craft(3, false, "red_dye", "blue_dye", "diamond", shape, "gunpowder", "glowstone_dust");
            star.set(DataComponents.CUSTOM_NAME, Component.literal("Spark"));
            var faded = both("green_dye", star, "yellow_dye");
            both(faded, "red_dye");
            both("paper", faded, "gunpowder", star);
            both("red_dye", "gunpowder", shape, shape);
        }
        both("firework_star", "red_dye");
        both("firework_star", "paper", "gunpowder");
        both("gunpowder", "red_dye", "diamond", "diamond");
        both("gunpowder", "red_dye", "glowstone_dust", "glowstone_dust");
        both("gunpowder", "gunpowder", "red_dye");
        both("firework_star", "firework_star", "red_dye");
        both("gunpowder", "paper", "paper");
        both("gunpowder", "gunpowder", "gunpowder", "paper");
        craft(3, true, "gunpowder", "gunpowder", "gunpowder", "gunpowder", "paper");
        for (int size : List.of(2, 3)) {
            craft(size, true, item("gunpowder", 3), item("paper", 4));
            craft(size, true, item("gunpowder", 3), item("red_dye", 4));
            craft(size, true, "honey_bottle", "honey_bottle", "honey_bottle", "honey_bottle");
            craft(size, false, "honey_bottle");
        }
        craft(3, false, "milk_bucket", "milk_bucket", "milk_bucket", "sugar", "egg", "sugar", "wheat", "wheat", "wheat");
        both("bowl", "brown_mushroom", "red_mushroom", "poppy");
        var missing = item("lingering_potion", 1);
        missing.remove(DataComponents.POTION_CONTENTS);
        ring(missing, "arrow");
        var raw = item("firework_star", 1);
        raw.remove(DataComponents.FIREWORK_EXPLOSION);
        both(raw, "red_dye");
        both(raw, "paper", "gunpowder");
        var unbreakable = item("iron_axe", 1);
        unbreakable.set(DataComponents.UNBREAKABLE, net.minecraft.util.Unit.INSTANCE);
        both(unbreakable, second);
        var shield = named("shield");
        shield.set(DataComponents.BASE_COLOR, net.minecraft.world.item.DyeColor.RED);
        both(shield, "white_banner");
        both("red_dye", "red_dye", "leather_boots");
        craft(3, true, "", item("angler_pottery_sherd", 3), "", item("brick", 2), "", item("archer_pottery_sherd", 2), "", item("brick", 2));
        craft(3, true, "gunpowder", "paper", "gunpowder", "gunpowder", "firework_star");
        craft(3, false, "gunpowder", "blue_dye", "red_dye", "yellow_dye", "green_dye", "white_dye", "gray_dye", "cyan_dye", "brown_dye");
        var test = MapItem.create(player.level(), -128, 123, (byte)0, false, true);
        ring(test, "paper");
    }
}
