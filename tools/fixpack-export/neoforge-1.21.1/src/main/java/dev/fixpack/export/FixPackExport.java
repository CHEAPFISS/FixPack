package dev.fixpack.export;

import com.google.gson.Gson;
import com.google.gson.GsonBuilder;
import com.mojang.logging.LogUtils;
import net.minecraft.commands.CommandSourceStack;
import net.minecraft.commands.Commands;
import net.minecraft.core.RegistryAccess;
import net.minecraft.core.registries.BuiltInRegistries;
import net.minecraft.network.chat.Component;
import net.minecraft.resources.ResourceLocation;
import net.minecraft.server.MinecraftServer;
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

import java.io.Writer;
import java.nio.charset.StandardCharsets;
import java.nio.file.AtomicMoveNotSupportedException;
import java.nio.file.Files;
import java.nio.file.Path;
import java.nio.file.StandardCopyOption;
import java.time.Instant;
import java.util.ArrayList;
import java.util.Arrays;
import java.util.Comparator;
import java.util.LinkedHashMap;
import java.util.List;
import java.util.Map;

/**
 * NeoForge 1.21.1 export mod: registers {@code /fixpack export} and writes a
 * compact {@code fixpack-index.json} (schemaVersion 1) with items and recipes.
 * Requires permission level 2 (OP / cheats enabled in single player).
 */
@Mod(FixPackExport.MOD_ID)
@EventBusSubscriber(modid = FixPackExport.MOD_ID)
public final class FixPackExport {
    public static final String MOD_ID = "fixpack_export";
    private static final String MOD_VERSION = "0.1.0";
    private static final Logger LOGGER = LogUtils.getLogger();
    private static final Gson GSON = new GsonBuilder().setPrettyPrinting().disableHtmlEscaping().create();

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
        try {
            Path output = defaultOutputPath(server);
            writeIndex(server, output);
            Component message = Component.literal("FixPack: индекс сохранён в " + output);
            source.sendSuccess(() -> message, true);
            return 1;
        } catch (Exception error) {
            LOGGER.error("FixPack export failed", error);
            Component message = Component.literal(
                "FixPack: не удалось экспортировать индекс: " + error.getMessage()
            );
            source.sendFailure(message);
            return 0;
        }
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

    /**
     * Builds deterministic JSON (items/recipes sorted by id, item tags sorted)
     * and writes it atomically: temp file in the target directory, then rename
     * with a non-atomic fallback when the filesystem does not support it.
     */
    private static void writeIndex(MinecraftServer server, Path output) throws Exception {
        Map<String, Object> root = new LinkedHashMap<>();
        root.put("schemaVersion", 1);

        Map<String, Object> generator = new LinkedHashMap<>();
        generator.put("name", "fixpack-export");
        generator.put("version", MOD_VERSION);
        root.put("generator", generator);

        root.put("minecraftVersion", server.getServerVersion());
        Map<String, Object> loader = new LinkedHashMap<>();
        loader.put("kind", "neoforge");
        loader.put("version", ModList.get()
            .getModContainerById("neoforge")
            .map(container -> container.getModInfo().getVersion().toString())
            .orElse("unknown"));
        root.put("loader", loader);
        root.put("generatedAt", Instant.now().toString());

        List<Map<String, Object>> items = new ArrayList<>();
        for (Item item : BuiltInRegistries.ITEM) {
            ResourceLocation id = BuiltInRegistries.ITEM.getKey(item);
            Map<String, Object> entry = new LinkedHashMap<>();
            entry.put("id", id.toString());
            entry.put("name", new ItemStack(item).getHoverName().getString());
            entry.put("modId", id.getNamespace());
            List<String> tags = item.builtInRegistryHolder().tags()
                .map(tag -> tag.location().toString())
                .sorted()
                .toList();
            entry.put("tags", tags);
            items.add(entry);
        }
        items.sort(Comparator.comparing(entry -> (String) entry.get("id")));
        root.put("items", items);

        RegistryAccess registryAccess = server.registryAccess();
        List<RecipeHolder<?>> holders = new ArrayList<>(server.getRecipeManager().getRecipes());
        holders.sort(Comparator.comparing(holder -> holder.id().toString()));

        List<Map<String, Object>> recipes = new ArrayList<>();
        for (RecipeHolder<?> holder : holders) {
            Recipe<?> recipe = holder.value();
            ResourceLocation id = holder.id();
            Map<String, Object> entry = new LinkedHashMap<>();
            entry.put("id", id.toString());
            ResourceLocation type = BuiltInRegistries.RECIPE_TYPE.getKey(recipe.getType());
            entry.put("type", type != null ? type.toString() : "unknown");
            entry.put("modId", id.getNamespace());

            List<Map<String, Object>> outputs = new ArrayList<>();
            ItemStack result = recipe.getResultItem(registryAccess);
            if (!result.isEmpty()) {
                Map<String, Object> stack = new LinkedHashMap<>();
                stack.put("item", BuiltInRegistries.ITEM.getKey(result.getItem()).toString());
                stack.put("count", Math.max(1, result.getCount()));
                outputs.add(stack);
            }
            entry.put("outputs", outputs);

            List<String> ingredients = new ArrayList<>();
            for (Ingredient ingredient : recipe.getIngredients()) {
                // Deterministic pick: smallest item id among the alternatives.
                String ingredientId = Arrays.stream(ingredient.getItems())
                    .filter(stack -> !stack.isEmpty())
                    .map(stack -> BuiltInRegistries.ITEM.getKey(stack.getItem()).toString())
                    .sorted()
                    .findFirst()
                    .orElse(null);
                if (ingredientId != null) {
                    ingredients.add(ingredientId);
                }
            }
            entry.put("ingredients", ingredients);
            recipes.add(entry);
        }
        root.put("recipes", recipes);

        Path parent = output.toAbsolutePath().getParent();
        if (parent != null) {
            Files.createDirectories(parent);
        }
        Path targetDir = parent != null ? parent : Path.of(".");
        Path temp = Files.createTempFile(targetDir, "fixpack-index-", ".tmp");
        try {
            try (Writer writer = Files.newBufferedWriter(temp, StandardCharsets.UTF_8)) {
                GSON.toJson(root, writer);
            }
            try {
                Files.move(temp, output, StandardCopyOption.REPLACE_EXISTING, StandardCopyOption.ATOMIC_MOVE);
            } catch (AtomicMoveNotSupportedException ignored) {
                Files.move(temp, output, StandardCopyOption.REPLACE_EXISTING);
            }
        } finally {
            Files.deleteIfExists(temp);
        }
        LOGGER.info("FixPack index written to {} ({} items, {} recipes)", output, items.size(), recipes.size());
    }
}
