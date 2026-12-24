package dev.fixpack.export.common;

import java.io.IOException;
import java.nio.file.Path;
import java.util.ArrayList;
import java.util.Comparator;
import java.util.List;
import java.util.Objects;

/**
 * Ordered, normalized index document shared by both NeoForge subprojects.
 * Items and recipes are sorted by id; item tags are sorted and deduplicated.
 */
public final class IndexDocument {
    public static final int SCHEMA_VERSION = 1;
    public static final String GENERATOR_NAME = "fixpack-export";
    public static final String LOADER_KIND = "neoforge";

    private final String generatorVersion;
    private final String minecraftVersion;
    private final String loaderVersion;
    private final String generatedAt;
    private final List<IndexItem> items;
    private final List<IndexRecipe> recipes;

    public IndexDocument(
        String generatorVersion,
        String minecraftVersion,
        String loaderVersion,
        String generatedAt,
        List<IndexItem> items,
        List<IndexRecipe> recipes
    ) {
        this.generatorVersion = Objects.requireNonNull(generatorVersion, "generatorVersion");
        this.minecraftVersion = Objects.requireNonNull(minecraftVersion, "minecraftVersion");
        this.loaderVersion = Objects.requireNonNull(loaderVersion, "loaderVersion");
        this.generatedAt = Objects.requireNonNull(generatedAt, "generatedAt");
        List<IndexItem> sortedItems = new ArrayList<>(items == null ? List.of() : items);
        sortedItems.sort(Comparator.comparing(IndexItem::id));
        this.items = List.copyOf(sortedItems);
        List<IndexRecipe> sortedRecipes = new ArrayList<>(recipes == null ? List.of() : recipes);
        sortedRecipes.sort(Comparator.comparing(IndexRecipe::id));
        this.recipes = List.copyOf(sortedRecipes);
    }

    public String generatorVersion() {
        return generatorVersion;
    }

    public String minecraftVersion() {
        return minecraftVersion;
    }

    public String loaderVersion() {
        return loaderVersion;
    }

    public String generatedAt() {
        return generatedAt;
    }

    public List<IndexItem> items() {
        return items;
    }

    public List<IndexRecipe> recipes() {
        return recipes;
    }

    public String toJson() {
        return IndexWriter.write(this);
    }

    public void writeTo(Path output) throws IOException {
        AtomicFiles.writeString(output, toJson());
    }
}
