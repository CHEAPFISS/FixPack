package dev.fixpack.export.common;

import java.util.Objects;

/** Item stack entry used by recipe outputs. */
public record IndexStack(String item, int count) {
    public IndexStack {
        Objects.requireNonNull(item, "item");
        if (count < 1) {
            throw new IllegalArgumentException("count must be >= 1");
        }
    }
}
