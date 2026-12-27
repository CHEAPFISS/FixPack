package dev.fixpack.export.common;

import java.util.List;
import java.util.Objects;

/** One item entry of `fixpack-index.json`. */
public record IndexItem(String id, String name, String modId, List<String> tags, String creativeTab) {
    public IndexItem {
        Objects.requireNonNull(id, "id");
        Objects.requireNonNull(name, "name");
        Objects.requireNonNull(modId, "modId");
        tags = tags == null
            ? List.of()
            : tags.stream().filter(Objects::nonNull).filter(tag -> !tag.isEmpty()).distinct().sorted().toList();
        String tab = creativeTab == null ? null : creativeTab.trim();
        creativeTab = tab == null || tab.isEmpty() ? null : tab;
    }
}
