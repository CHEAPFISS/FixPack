package dev.fixpack.export;

import com.mojang.logging.LogUtils;
import dev.fixpack.export.common.ExportCoordinator;
import dev.fixpack.export.common.IndexDocument;
import dev.fixpack.export.common.IndexItem;
import dev.fixpack.export.common.IndexRecipe;
import dev.fixpack.export.common.IndexStack;
import net.minecraft.commands.CommandSourceStack;
import net.minecraft.commands.Commands;
import net.minecraft.core.RegistryAccess;
import net.minecraft.core.registries.BuiltInRegistries;
import net.minecraft.network.chat.Component;
import net.minecraft.resources.ResourceLocation;
import net.minecraft.server.MinecraftServer;
import net.minecraft.world.item.CreativeModeTab;
import net.minecraft.world.item.CreativeModeTabs;
import net.minecraft.world.item.Item;
import net.minecraft.world.item.ItemStack;
import net.minecraft.world.item.crafting.Ingredient;
import net.minecraft.world.item.crafting.Recipe;
import net.minecraft.world.item.crafting.RecipeHolder;
import net.neoforged.bus.api.SubscribeEvent;
import net.neoforged.fml.ModList;
import net.neoforged.fml.common.EventBusSubscriber;
import net.neoforged.fml.common.Mod;
import net.neoforged.fml.loading.FMLPaths;
import net.neoforged.neoforge.event.RegisterCommandsEvent;
import org.slf4j.Logger;

import java.nio.file.Path;
import java.time.Instant;
import java.util.ArrayList;
import java.util.Arrays;
import java.util.Collection;
import java.util.Comparator;
import java.util.HashMap;
import java.util.List;
import java.util.Map;
import java.util.concurrent.CompletableFuture;

/**
 * NeoForge 1.21.1 export mod: registers {@code /fixpack export}. Data is
 * snapshotted on the server thread, while JSON serialization and the atomic
 * write run in a background worker. Requires permission level 2.
 */
@Mod(FixPackExport.MOD_ID)
@EventBusSubscriber(modid = FixPackExport.MOD_ID)
public final class FixPackExport {
    public static final String MOD_ID = "fixpack_export";
    private static final String MOD_VERSION = "0.2.0";
    private static final Logger LOGGER = LogUtils.getLogger();
    private static final ExportCoordinator EXPORT = new ExportCoordinator("fixpack-export");

    @SubscribeEvent
    public static void onRegisterCommands(RegisterCommandsEvent event) {
        event.getDispatcher().register(
            Commands.literal("fixpack")
                .requires(source -> source.hasPermission(2))
                .then(Commands.literal("export")
                    .executes(context -> export(context.getSource())))
        );
    }

    private static int export(CommandSourceStack source) {
        MinecraftServer server = source.getServer();
        if (EXPORT.isBusy()) {
            source.sendFailure(Component.literal("FixPack: экспорт уже выполняется"));
            return 0;
        }
        IndexDocument document;
        try {
            document = buildDocument(server);
        } catch (RuntimeException error) {
            LOGGER.error("FixPack export snapshot failed", error);
            source.sendFailure(Component.literal(
                "FixPack: не удалось собрать данные для экспорта: " + ExportCoordinator.describe(error)
            ));
            return 0;
        }
        Path output = defaultOutputPath(server);
        CompletableFuture<Path> future;
        try {
            future = EXPORT.submit(document, output);
        } catch (RuntimeException error) {
            LOGGER.error("FixPack export failed to start", error);
            source.sendFailure(Component.literal(
                "FixPack: не удалось запустить экспорт: " + ExportCoordinator.describe(error)
            ));
            return 0;
        }
        source.sendSuccess(
            () -> Component.literal("FixPack: экспорт запущен, файл появится после завершения: " + output),
            false
        );
        future.whenComplete((path, error) -> {
            try {
                server.execute(() -> {
                    if (error != null) {
                        LOGGER.error("FixPack export failed", ExportCoordinator.rootCause(error));
                        source.sendFailure(Component.literal(
                            "FixPack: не удалось экспортировать индекс: " + ExportCoordinator.describe(error)
                        ));
                    } else {
                        LOGGER.info(
                            "FixPack index written to {} ({} items, {} recipes)",
                            path,
                            document.items().size(),
                            document.recipes().size()
                        );
                        source.sendSuccess(
                            () -> Component.literal("FixPack: индекс сохранён в " + path),
                            true
                        );
                    }
                });
            } catch (RuntimeException rejected) {
                LOGGER.error("FixPack export result could not be delivered", rejected);
            }
        });
        return 1;
    }

    /**
     * Client instances write to the game directory root; dedicated servers use
     * {@code config/fixpack/} so the file stays next to other mod configs.
     */
    private static Path defaultOutputPath(MinecraftServer server) {
        Path gameDir = FMLPaths.GAMEDIR.get();
        return server.isDedicatedServer()
            ? gameDir.resolve("config").resolve("fixpack").resolve("fixpack-index.json")
            : gameDir.resolve("fixpack-index.json");
    }

    private static IndexDocument buildDocument(MinecraftServer server) {
        Map<ResourceLocation, String> creativeTabs = collectCreativeTabs(server);
        List<IndexItem> items = new ArrayList<>();
        for (Item item : BuiltInRegistries.ITEM) {
            ResourceLocation id = BuiltInRegistries.ITEM.getKey(item);
            List<String> tags = item.builtInRegistryHolder().tags()
                .map(tag -> tag.location().toString())
                .toList();
            items.add(new IndexItem(
                id.toString(),
                new ItemStack(item).getHoverName().getString(),
                id.getNamespace(),
                tags,
                creativeTabs.get(id)
            ));
        }

        RegistryAccess registryAccess = server.registryAccess();
        List<IndexRecipe> recipes = new ArrayList<>();
        for (RecipeHolder<?> holder : server.getRecipeManager().getRecipes()) {
            Recipe<?> recipe = holder.value();
            ResourceLocation id = holder.id();
            ResourceLocation type = BuiltInRegistries.RECIPE_TYPE.getKey(recipe.getType());
            List<IndexStack> outputs = new ArrayList<>();
            ItemStack result = recipe.getResultItem(registryAccess);
            if (!result.isEmpty()) {
                outputs.add(new IndexStack(
                    BuiltInRegistries.ITEM.getKey(result.getItem()).toString(),
                    Math.max(1, result.getCount())
                ));
            }
            List<String> ingredients = new ArrayList<>();
            for (Ingredient ingredient : recipe.getIngredients()) {
                // Deterministic pick: smallest item id among the alternatives.
                Arrays.stream(ingredient.getItems())
                    .filter(stack -> !stack.isEmpty())
                    .map(stack -> BuiltInRegistries.ITEM.getKey(stack.getItem()).toString())
                    .sorted()
                    .findFirst()
                    .ifPresent(ingredients::add);
            }
            recipes.add(new IndexRecipe(
                id.toString(),
                type != null ? type.toString() : "unknown",
                id.getNamespace(),
                outputs,
                ingredients
            ));
        }

        String loaderVersion = ModList.get()
            .getModContainerById("neoforge")
            .map(container -> container.getModInfo().getVersion().toString())
            .orElse("unknown");
        return new IndexDocument(
            MOD_VERSION,
            server.getServerVersion(),
            loaderVersion,
            Instant.now().toString(),
            items,
            recipes
        );
    }

    /**
     * Maps each item to the first creative tab (sorted by tab id) that shows
     * it. Search/inventory tabs are ignored. Tab failures never break export.
     */
    private static Map<ResourceLocation, String> collectCreativeTabs(MinecraftServer server) {
        Map<ResourceLocation, String> result = new HashMap<>();
        try {
            CreativeModeTabs.tryRebuildTabContents(
                server.getWorldData().enabledFeatures(), true, server.registryAccess()
            );
            List<Map.Entry<String, CreativeModeTab>> tabs = new ArrayList<>();
            for (CreativeModeTab tab : BuiltInRegistries.CREATIVE_MODE_TAB) {
                ResourceLocation tabId = BuiltInRegistries.CREATIVE_MODE_TAB.getKey(tab);
                if (tabId == null) {
                    continue;
                }
                String key = tabId.toString();
                if (key.equals("minecraft:search") || key.equals("minecraft:inventory")) {
                    continue;
                }
                tabs.add(Map.entry(key, tab));
            }
            tabs.sort(Comparator.comparing(Map.Entry::getKey));
            for (Map.Entry<String, CreativeModeTab> entry : tabs) {
                Collection<ItemStack> displayItems = entry.getValue().getDisplayItems();
                if (displayItems == null) {
                    continue;
                }
                for (ItemStack stack : displayItems) {
                    if (stack.isEmpty()) {
                        continue;
                    }
                    ResourceLocation itemId = BuiltInRegistries.ITEM.getKey(stack.getItem());
                    result.putIfAbsent(itemId, entry.getKey());
                }
            }
        } catch (RuntimeException error) {
            LOGGER.warn("FixPack export: failed to collect creative tabs, creativeTab omitted", error);
            return Map.of();
        }
        return result;
    }
}
