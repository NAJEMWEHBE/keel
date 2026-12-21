package dev.keel.android;

import java.io.ByteArrayInputStream;
import java.io.File;
import java.io.FileOutputStream;
import java.io.IOException;
import java.io.InputStream;
import java.nio.file.Files;
import java.util.Arrays;
import java.util.LinkedHashMap;
import java.util.Map;

public class ModelAssetExtractorTest {
    private static int passed;

    private static void check(boolean result) {
        if (!result) throw new AssertionError("case " + (passed + 1));
        passed++;
    }

    /** In-memory assets/ tree; counts every open(). */
    static class FakeAssets implements ModelAssetExtractor.AssetSource {
        final Map<String, byte[]> files = new LinkedHashMap<>();
        int opens;
        boolean missingDir;

        @Override public String[] list(String dir) throws IOException {
            if (missingDir) throw new IOException("no such asset dir");
            return files.keySet().stream()
                    .filter(p -> p.startsWith(dir + "/"))
                    .map(p -> p.substring(dir.length() + 1))
                    .toArray(String[]::new);
        }

        @Override public InputStream open(String path) throws IOException {
            byte[] data = files.get(path);
            if (data == null) throw new IOException("missing " + path);
            opens++;
            return new ByteArrayInputStream(data);
        }
    }

    private static byte[] bytes(int size, int seed) {
        byte[] b = new byte[size];
        for (int i = 0; i < size; i++) b[i] = (byte) (i * 31 + seed);
        return b;
    }

    private static boolean sameFile(File f, byte[] expected) throws IOException {
        return f.isFile() && Arrays.equals(Files.readAllBytes(f.toPath()), expected);
    }

    private static void deleteTree(File f) {
        File[] kids = f.listFiles();
        if (kids != null) for (File k : kids) deleteTree(k);
        f.delete();
    }

    public static void main(String[] args) throws Exception {
        File root = Files.createTempDirectory("keel-model-extract").toFile();
        File out = new File(root, "files/models");
        try {
            check(ModelAssetExtractor.isModelName("vault.glb") && ModelAssetExtractor.isModelName("SUB.GLB"));
            check(!ModelAssetExtractor.isModelName("../evil.glb") && !ModelAssetExtractor.isModelName("a/b.glb"));
            check(!ModelAssetExtractor.isModelName(".hidden.glb") && !ModelAssetExtractor.isModelName("skin.json"));

            FakeAssets assets = new FakeAssets();
            byte[] surface = bytes(200_000, 1);
            byte[] kelp = bytes(70_001, 2);
            assets.files.put("models/surface.glb", surface);
            assets.files.put("models/kelp.glb", kelp);
            assets.files.put("models/readme.txt", bytes(10, 3));
            assets.files.put("models/..evil.glb", bytes(10, 4));
            assets.files.put("skin.json", bytes(10, 5));

            // First boot copies every model, nothing else.
            ModelAssetExtractor.Result r = ModelAssetExtractor.extract(assets, "models", out, "apk-1");
            check(r.copied.size() == 2 && r.skipped.isEmpty());
            check(sameFile(new File(out, "surface.glb"), surface));
            check(sameFile(new File(out, "kelp.glb"), kelp));
            check(!new File(out, "readme.txt").exists() && !new File(out, "..evil.glb").exists());
            check(!new File(root, "files/evil.glb").exists());

            // Second boot with the same APK copies nothing and opens nothing.
            assets.opens = 0;
            r = ModelAssetExtractor.extract(assets, "models", out, "apk-1");
            check(r.copied.isEmpty() && r.skipped.size() == 2 && assets.opens == 0);

            // A truncated file on disk is copied again, the healthy one is not.
            try (FileOutputStream f = new FileOutputStream(new File(out, "kelp.glb"))) {
                f.write(kelp, 0, 100);
            }
            r = ModelAssetExtractor.extract(assets, "models", out, "apk-1");
            check(r.copied.equals(Arrays.asList("kelp.glb")) && r.skipped.equals(Arrays.asList("surface.glb")));
            check(sameFile(new File(out, "kelp.glb"), kelp));

            // A new APK refreshes every model.
            byte[] kelp2 = bytes(80_000, 9);
            assets.files.put("models/kelp.glb", kelp2);
            r = ModelAssetExtractor.extract(assets, "models", out, "apk-2");
            check(r.copied.size() == 2);
            check(sameFile(new File(out, "kelp.glb"), kelp2));

            // A model dropped from the APK is removed; files we never wrote stay.
            File own = new File(out, "custom.glb");
            Files.write(own.toPath(), bytes(5, 6));
            assets.files.remove("models/surface.glb");
            r = ModelAssetExtractor.extract(assets, "models", out, "apk-2");
            check(r.removed.equals(Arrays.asList("surface.glb")));
            check(!new File(out, "surface.glb").exists() && !new File(out, "surface.glb.stamp").exists());
            check(own.isFile());

            // No temporary files are left behind.
            File[] left = out.listFiles();
            check(left != null && Arrays.stream(left).noneMatch(f -> f.getName().endsWith(".tmp")));

            // An APK without assets/models is fine.
            assets.missingDir = true;
            r = ModelAssetExtractor.extract(assets, "models", new File(root, "empty"), "apk-3");
            check(r.copied.isEmpty() && new File(root, "empty").isDirectory());

            // A failing asset read leaves no partial model behind.
            FakeAssets broken = new FakeAssets() {
                @Override public InputStream open(String path) throws IOException {
                    return new InputStream() {
                        int n;
                        @Override public int read() throws IOException {
                            if (n++ > 10) throw new IOException("read error");
                            return 7;
                        }
                    };
                }
            };
            broken.files.put("models/vault.glb", bytes(1, 1));
            File out2 = new File(root, "broken");
            boolean threw = false;
            try {
                ModelAssetExtractor.extract(broken, "models", out2, "apk-1");
            } catch (IOException expected) {
                threw = true;
            }
            check(threw && !new File(out2, "vault.glb").exists() && !new File(out2, "vault.glb.tmp").exists());
        } finally {
            deleteTree(root);
        }
        System.out.println("ModelAssetExtractorTest PASS " + passed);
    }
}
