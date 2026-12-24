package dev.fixpack.export.common;

import java.util.List;
import java.util.Objects;

/** One recipe entry of `fixpack-index.json`. */
public record IndexRecipe(
    String id,
    String type,
    String modId,
    List<IndexStack> outputs,
    List<String> ingredients
) {
    public IndexRecipe {
        Objects.requireNonNull(id, "id");
        Objects.requireNonNull(type, "type");
        Objects.requireNonNull(modId, "modId");
        outputs = outputs == null ? List.of() : List.copyOf(outputs);
        ingredients = ingredients == null
            ? List.of()
            : ingredients.stream().filter(Objects::nonNull).filter(value -> !value.isEmpty()).toList();
    }
}
