package dev.fixpack.export.common;

import java.util.List;

/** Deterministic pretty JSON writer for the schemaVersion 1 index format. */
public final class IndexWriter {
    private IndexWriter() {
    }

    public static String write(IndexDocument document) {
        StringBuilder json = new StringBuilder(4096);
        json.append("{\n");
        field(json, 1, "schemaVersion");
        json.append(IndexDocument.SCHEMA_VERSION).append(",\n");

        field(json, 1, "generator");
        json.append("{\n");
        field(json, 2, "name");
        string(json, IndexDocument.GENERATOR_NAME);
        json.append(",\n");
        field(json, 2, "version");
        string(json, document.generatorVersion());
        json.append("\n  },\n");

        field(json, 1, "minecraftVersion");
        string(json, document.minecraftVersion());
        json.append(",\n");

        field(json, 1, "loader");
        json.append("{\n");
        field(json, 2, "kind");
        string(json, IndexDocument.LOADER_KIND);
        json.append(",\n");
        field(json, 2, "version");
        string(json, document.loaderVersion());
        json.append("\n  },\n");

        field(json, 1, "generatedAt");
        string(json, document.generatedAt());
        json.append(",\n");

        field(json, 1, "items");
        appendItems(json, document);
        json.append(",\n");

        field(json, 1, "recipes");
        appendRecipes(json, document);
        json.append("\n}\n");
        return json.toString();
    }

    private static void appendItems(StringBuilder json, IndexDocument document) {
        if (document.items().isEmpty()) {
            json.append("[]");
            return;
        }
        json.append("[\n");
        for (int index = 0; index < document.items().size(); index++) {
            IndexItem item = document.items().get(index);
            json.append("    {\n");
            field(json, 3, "id");
            string(json, item.id());
            json.append(",\n");
            field(json, 3, "name");
            string(json, item.name());
            json.append(",\n");
            field(json, 3, "modId");
            string(json, item.modId());
            json.append(",\n");
            field(json, 3, "tags");
            appendStringArray(json, item.tags(), 3);
            if (item.creativeTab() != null) {
                json.append(",\n");
                field(json, 3, "creativeTab");
                string(json, item.creativeTab());
            }
            json.append("\n    }");
            if (index + 1 < document.items().size()) {
                json.append(',');
            }
            json.append('\n');
        }
        json.append("  ]");
    }

    private static void appendRecipes(StringBuilder json, IndexDocument document) {
        if (document.recipes().isEmpty()) {
            json.append("[]");
            return;
        }
        json.append("[\n");
        for (int index = 0; index < document.recipes().size(); index++) {
            IndexRecipe recipe = document.recipes().get(index);
            json.append("    {\n");
            field(json, 3, "id");
            string(json, recipe.id());
            json.append(",\n");
            field(json, 3, "type");
            string(json, recipe.type());
            json.append(",\n");
            field(json, 3, "modId");
            string(json, recipe.modId());
            json.append(",\n");
            field(json, 3, "outputs");
            appendOutputs(json, recipe.outputs());
            json.append(",\n");
            field(json, 3, "ingredients");
            appendStringArray(json, recipe.ingredients(), 3);
            json.append("\n    }");
            if (index + 1 < document.recipes().size()) {
                json.append(',');
            }
            json.append('\n');
        }
        json.append("  ]");
    }

    private static void appendOutputs(StringBuilder json, List<IndexStack> outputs) {
        if (outputs.isEmpty()) {
            json.append("[]");
            return;
        }
        json.append("[\n");
        for (int index = 0; index < outputs.size(); index++) {
            IndexStack stack = outputs.get(index);
            json.append("      {\n");
            field(json, 4, "item");
            string(json, stack.item());
            json.append(",\n");
            field(json, 4, "count");
            json.append(stack.count()).append("\n      }");
            if (index + 1 < outputs.size()) {
                json.append(',');
            }
            json.append('\n');
        }
        json.append("    ]");
    }

    private static void appendStringArray(StringBuilder json, List<String> values, int depth) {
        if (values.isEmpty()) {
            json.append("[]");
            return;
        }
        String padding = "  ".repeat(depth);
        String itemPadding = "  ".repeat(depth + 1);
        json.append("[\n");
        for (int index = 0; index < values.size(); index++) {
            json.append(itemPadding);
            string(json, values.get(index));
            if (index + 1 < values.size()) {
                json.append(',');
            }
            json.append('\n');
        }
        json.append(padding).append(']');
    }

    private static void field(StringBuilder json, int depth, String name) {
        json.append("  ".repeat(depth)).append('"').append(name).append("\": ");
    }

    private static void string(StringBuilder json, String value) {
        json.append('"');
        for (int index = 0; index < value.length(); index++) {
            char character = value.charAt(index);
            switch (character) {
                case '"' -> json.append("\\\"");
                case '\\' -> json.append("\\\\");
                case '\b' -> json.append("\\b");
                case '\f' -> json.append("\\f");
                case '\n' -> json.append("\\n");
                case '\r' -> json.append("\\r");
                case '\t' -> json.append("\\t");
                default -> {
                    if (character < 0x20) {
                        json.append(String.format("\\u%04x", (int) character));
                    } else {
                        json.append(character);
                    }
                }
            }
        }
        json.append('"');
    }
}
