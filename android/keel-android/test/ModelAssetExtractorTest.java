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
            check(ModelAssetExtractor.isModelName("scene.json") && !ModelAssetExtractor.isModelName("a/scene.json"));

            // The data and pictures a model keeps in files beside it travel with it.
            FakeAssets sides = new FakeAssets();
            String[] besideModel = {"rock.glb", "rock(a).bin", "Stone.PNG", "moss.jpg", "sand.jpeg", "scene.json"};
            for (String name : besideModel) sides.files.put("models/" + name, bytes(5_000, name.length()));
            sides.files.put("models/notes.txt", bytes(10, 1));
            sides.files.put("models/other.json", bytes(10, 1));
            sides.files.put("models/.hidden.png", bytes(10, 1));
            sides.files.put("models/..up.bin", bytes(10, 1));
            File sideOut = new File(root, "sides");
            ModelAssetExtractor.Result s = ModelAssetExtractor.extract(sides, "models", sideOut, "apk-1");
            check(s.copied.size() == besideModel.length && s.failed.isEmpty());
            for (String name : besideModel) check(sameFile(new File(sideOut, name), bytes(5_000, name.length())));
            check(!new File(sideOut, "notes.txt").exists() && !new File(sideOut, ".hidden.png").exists());
            check(ModelAssetExtractor.extract(sides, "models", sideOut, "apk-1").copied.isEmpty());
            // One that is gone from the next APK goes from the disk too.
            sides.files.remove("models/Stone.PNG");
            s = ModelAssetExtractor.extract(sides, "models", sideOut, "apk-2");
            check(s.removed.equals(Arrays.asList("Stone.PNG")) && !new File(sideOut, "Stone.PNG").exists());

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
            check(r.copied.isEmpty() && r.failed.isEmpty() && new File(root, "empty").isDirectory());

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
            r = ModelAssetExtractor.extract(broken, "models", out2, "apk-1");
            check(r.failed.equals(Arrays.asList("vault.glb")) && r.copied.isEmpty()
                    && !new File(out2, "vault.glb").exists() && !new File(out2, "vault.glb.tmp").exists());

            // Finding 1: a failed asset listing never deletes models extracted earlier.
            FakeAssets flaky = new FakeAssets();
            byte[] vault = bytes(90_000, 11);
            byte[] reef = bytes(40_000, 12);
            flaky.files.put("models/vault.glb", vault);
            flaky.files.put("models/reef.glb", reef);
            File out3 = new File(root, "flaky");
            ModelAssetExtractor.extract(flaky, "models", out3, "apk-1");
            flaky.missingDir = true;
            r = ModelAssetExtractor.extract(flaky, "models", out3, "apk-1");
            check(r.listFailed && r.removed.isEmpty());
            check(sameFile(new File(out3, "vault.glb"), vault) && sameFile(new File(out3, "reef.glb"), reef));
            check(new File(out3, "vault.glb.stamp").isFile() && new File(out3, "reef.glb.stamp").isFile());

            // Finding 2: one unreadable model does not stop the healthy ones or the cleanup.
            byte[] good = bytes(150_000, 13);
            FakeAssets mixed = new FakeAssets() {
                @Override public InputStream open(String path) throws IOException {
                    if (!path.endsWith("a_bad.glb")) return super.open(path);
                    return new InputStream() {
                        int n;
                        @Override public int read() throws IOException {
                            if (n++ > 100) throw new IOException("corrupt asset");
                            return 3;
                        }
                    };
                }
            };
            mixed.files.put("models/a_bad.glb", bytes(1, 1));
            mixed.files.put("models/b_good.glb", good);
            File out4 = new File(root, "mixed");
            out4.mkdirs();
            Files.write(new File(out4, "old.glb").toPath(), bytes(5, 7));
            Files.write(new File(out4, "old.glb.stamp").toPath(), "apk-0\n5".getBytes("UTF-8"));
            Files.write(new File(out4, "leftover.glb.tmp").toPath(), bytes(5, 8));
            r = null;
            try {
                r = ModelAssetExtractor.extract(mixed, "models", out4, "apk-1");
            } catch (IOException e) {
                // Old behaviour: the first bad file aborted the whole run.
            }
            check(sameFile(new File(out4, "b_good.glb"), good) && new File(out4, "b_good.glb.stamp").isFile());
            check(!new File(out4, "a_bad.glb").exists() && !new File(out4, "a_bad.glb.stamp").exists());
            File[] left4 = out4.listFiles();
            check(left4 != null && Arrays.stream(left4).noneMatch(f -> f.getName().endsWith(".tmp")));
            check(!new File(out4, "old.glb").exists() && !new File(out4, "old.glb.stamp").exists());
            check(r != null && r.copied.equals(Arrays.asList("b_good.glb"))
                    && r.failed.equals(Arrays.asList("a_bad.glb"))
                    && r.removed.equals(Arrays.asList("old.glb")) && !r.listFailed);
        } finally {
            deleteTree(root);
        }
        System.out.println("ModelAssetExtractorTest PASS " + passed);
    }
}
