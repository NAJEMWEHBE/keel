package dev.keel.android;

import java.io.*;
import java.nio.charset.StandardCharsets;
import java.security.MessageDigest;
import java.util.concurrent.*;

public final class RattleOracle {
    private final File emulator, oracle;
    private final String emulatorHash, oracleHash;
    private volatile boolean ready;

    public RattleOracle(File directory, String emulatorHash, String oracleHash) {
        emulator = new File(directory, "libqemu_x86_64.so");
        oracle = new File(directory, "librattle_oracle.so");
        this.emulatorHash = emulatorHash;
        this.oracleHash = oracleHash;
    }

    public boolean ready() { return ready; }

    private static boolean matches(File file, String expected) throws Exception {
        if (!file.isFile() || expected == null || expected.length() != 64) return false;
        MessageDigest digest = MessageDigest.getInstance("SHA-256");
        try (InputStream in = new FileInputStream(file)) {
            byte[] buffer = new byte[16384];
            int n;
            while ((n = in.read(buffer)) != -1) digest.update(buffer, 0, n);
        }
        StringBuilder hex = new StringBuilder();
        for (byte b : digest.digest()) hex.append(String.format("%02x", b & 255));
        return expected.equalsIgnoreCase(hex.toString());
    }

    public boolean verify() {
        try {
            ready = matches(emulator, emulatorHash) && matches(oracle, oracleHash);
        } catch (Exception e) {
            ready = false;
        }
        return ready;
    }

    // Call from a worker. Drain both pipes while feeding stdin so a full pipe
    // cannot prevent the deadline from expiring.
    public String run(String script, long timeoutMs) {
        if (timeoutMs <= 0 || !verify()) return null;
        ExecutorService workers = Executors.newFixedThreadPool(3);
        Process child = null;
        try {
            Process p = new ProcessBuilder(emulator.getAbsolutePath(), oracle.getAbsolutePath()).start();
            child = p;
            Future<String> out = workers.submit(() -> read(p.getInputStream()));
            Future<String> err = workers.submit(() -> read(p.getErrorStream()));
            Future<Void> input = workers.submit(() -> {
                try (OutputStream stream = p.getOutputStream()) {
                    stream.write(script.getBytes(StandardCharsets.UTF_8));
                }
                return null;
            });
            long end = System.nanoTime() + TimeUnit.MILLISECONDS.toNanos(timeoutMs);
            if (!p.waitFor(timeoutMs, TimeUnit.MILLISECONDS) || p.exitValue() != 0) {
                ready = false;
                return null;
            }
            input.get(end - System.nanoTime(), TimeUnit.NANOSECONDS);
            err.get(end - System.nanoTime(), TimeUnit.NANOSECONDS);
            return out.get(end - System.nanoTime(), TimeUnit.NANOSECONDS);
        } catch (Exception e) {
            if (e instanceof InterruptedException) Thread.currentThread().interrupt();
            ready = false;
            return null;
        } finally {
            if (child != null && child.isAlive()) child.destroyForcibly();
            workers.shutdownNow();
        }
    }

    private static String read(InputStream stream) throws IOException {
        try (InputStream in = stream) {
            ByteArrayOutputStream bytes = new ByteArrayOutputStream();
            byte[] buffer = new byte[4096];
            int n;
            while ((n = in.read(buffer)) != -1) {
                if (bytes.size() + n > 1048576) throw new IOException("Output limit");
                bytes.write(buffer, 0, n);
            }
            return bytes.toString("UTF-8");
        }
    }
}
