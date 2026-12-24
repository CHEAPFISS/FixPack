package dev.fixpack.export.common;

import java.util.concurrent.CompletableFuture;
import java.util.concurrent.CompletionException;
import java.util.concurrent.ExecutorService;
import java.util.concurrent.Executors;
import java.util.concurrent.atomic.AtomicBoolean;

/**
 * Runs JSON serialization and disk writes off the server thread, one export at
 * a time. The daemon worker thread never keeps the JVM alive on shutdown.
 */
public final class ExportCoordinator {
    private final AtomicBoolean busy = new AtomicBoolean();
    private final ExecutorService executor;

    public ExportCoordinator(String threadName) {
        this.executor = Executors.newSingleThreadExecutor(runnable -> {
            Thread thread = new Thread(runnable, threadName);
            thread.setDaemon(true);
            return thread;
        });
    }

    public boolean isBusy() {
        return busy.get();
    }

    public CompletableFuture<java.nio.file.Path> submit(IndexDocument document, java.nio.file.Path output) {
        if (!busy.compareAndSet(false, true)) {
            throw new IllegalStateException("Экспорт уже выполняется");
        }
        try {
            return CompletableFuture.supplyAsync(() -> {
                try {
                    document.writeTo(output);
                    return output;
                } catch (java.io.IOException error) {
                    throw new CompletionException(error);
                } finally {
                    busy.set(false);
                }
            }, executor);
        } catch (RuntimeException error) {
            busy.set(false);
            throw error;
        }
    }

    public static Throwable rootCause(Throwable error) {
        Throwable current = error;
        while ((current instanceof CompletionException) && current.getCause() != null) {
            current = current.getCause();
        }
        return current;
    }

    public static String describe(Throwable error) {
        Throwable cause = rootCause(error);
        String message = cause.getMessage();
        return message == null || message.isBlank() ? cause.toString() : message;
    }
}
