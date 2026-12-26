package dev.keel.android;

import java.io.File;
import java.io.FileOutputStream;
import java.io.IOException;
import java.io.InputStream;
import java.nio.charset.StandardCharsets;
import java.util.ArrayList;
import java.util.HashSet;
import java.util.List;
import java.util.Locale;
import java.util.Set;

/**
 * Copies the models, the data and pictures that travel beside them
 * ({@code .glb}, {@code .bin}, {@code .png}, {@code .jpg} and {@code .jpeg} in
 * {@code assets/models/}) and {@code assets/models/scene.json} out of the APK
 * into a plain folder the native engine can open by path.
 *
 * <p>Pure Java (no Android imports) so it runs in the JVM unit tests. A file is
 * skipped when it is already on disk with a matching {@code <name>.stamp}
 * (the APK stamp plus the file length), so later boots copy nothing. Each copy
 * goes to a temporary file, is synced, and is then renamed into place, so a
 * power cut never leaves a half-written model behind. Models this class
 * extracted earlier that are no longer in the APK are removed.
 *
 * <p>One unreadable asset is recorded in {@link Result#failed} and never stops
 * the other models. When the asset folder cannot be listed, nothing on disk is
 * removed ({@link Result#listFailed}), so a passing fault never wipes good models.
 */
public final class ModelAssetExtractor {
    /** Read access to the APK assets (AssetManager on device, a map in tests). */
    public interface AssetSource {
        /** File names directly inside {@code dir}; empty or an exception when it does not exist. */
        String[] list(String dir) throws IOException;

        InputStream open(String path) throws IOException;
    }

    /** What one {@link #extract} call did. */
    public static final class Result {
        public final List<String> copied = new ArrayList<>();
        public final List<String> skipped = new ArrayList<>();
        public final List<String> removed = new ArrayList<>();
        /** Models whose copy failed this run; any older copy on disk is kept. */
        public final List<String> failed = new ArrayList<>();
        /** True when the asset folder could not be listed, so no stale model was removed. */
        public boolean listFailed;
    }

    private static final String STAMP = ".stamp";
    private static final String TEMP = ".tmp";
    private static final String[] ENDINGS = {".glb", ".bin", ".png", ".jpg", ".jpeg"};

    private ModelAssetExtractor() {}

    /** A model, or a file a model may ask for, with no folder parts; or the scene file. */
    static boolean isModelName(String name) {
        if (name == null || name.isEmpty() || name.startsWith(".")) return false;
        if (name.contains("/") || name.contains("\\") || name.contains("..")) return false;
        String lower = name.toLowerCase(Locale.ROOT);
        for (String ending : ENDINGS) {
            if (lower.endsWith(ending)) return true;
        }
        return name.equals("scene.json");
    }

    public static Result extract(AssetSource assets, String assetDir, File outDir, String apkStamp)
            throws IOException {
        Result result = new Result();
        if (!outDir.isDirectory() && !outDir.mkdirs()) {
            throw new IOException("cannot create " + outDir);
        }
        String[] names = null;
        try {
            names = assets.list(assetDir);
        } catch (IOException e) {
            result.listFailed = true;
        }
        Set<String> wanted = new HashSet<>();
        if (names != null) {
            for (String name : names) {
                if (!isModelName(name)) continue;
                wanted.add(name);
                File target = new File(outDir, name);
                File stamp = new File(outDir, name + STAMP);
                if (upToDate(target, stamp, apkStamp)) {
                    result.skipped.add(name);
                    continue;
                }
                try {
                    long length = copy(assets, assetDir + "/" + name, outDir, name);
                    writeAtomically(outDir, name + STAMP,
                            (apkStamp + "\n" + length).getBytes(StandardCharsets.UTF_8));
                    result.copied.add(name);
                } catch (IOException e) {
                    result.failed.add(name);
                }
            }
        }
        File[] existing = outDir.listFiles();
        if (existing != null) {
            for (File f : existing) {
                String name = f.getName();
                if (name.endsWith(TEMP)) {
                    f.delete();
                } else if (!result.listFailed && isModelName(name) && !wanted.contains(name)
                        && new File(outDir, name + STAMP).isFile()) {
                    f.delete();
                    new File(outDir, name + STAMP).delete();
                    result.removed.add(name);
                }
            }
        }
        return result;
    }

    private static boolean upToDate(File target, File stamp, String apkStamp) {
        if (!target.isFile() || !stamp.isFile()) return false;
        try {
            String text = new String(java.nio.file.Files.readAllBytes(stamp.toPath()),
                    StandardCharsets.UTF_8);
            return text.equals(apkStamp + "\n" + target.length());
        } catch (IOException e) {
            return false;
        }
    }

    private static long copy(AssetSource assets, String path, File outDir, String name)
            throws IOException {
        File tmp = new File(outDir, name + TEMP);
        long length = 0;
        try (InputStream in = assets.open(path); FileOutputStream out = new FileOutputStream(tmp)) {
            byte[] block = new byte[64 * 1024];
            int n;
            while ((n = in.read(block)) != -1) {
                out.write(block, 0, n);
                length += n;
            }
            out.flush();
            out.getFD().sync();
        } catch (IOException e) {
            tmp.delete();
            throw e;
        }
        moveInto(tmp, new File(outDir, name));
        return length;
    }

    private static void writeAtomically(File dir, String name, byte[] bytes) throws IOException {
        File tmp = new File(dir, name + TEMP);
        try (FileOutputStream out = new FileOutputStream(tmp)) {
            out.write(bytes);
            out.flush();
            out.getFD().sync();
        } catch (IOException e) {
            tmp.delete();
            throw e;
        }
        moveInto(tmp, new File(dir, name));
    }

    private static void moveInto(File tmp, File target) throws IOException {
        if (tmp.renameTo(target)) return;
        // Some file systems refuse to rename over an existing file.
        if (target.exists() && !target.delete()) {
            tmp.delete();
            throw new IOException("cannot replace " + target);
        }
        if (!tmp.renameTo(target)) {
            tmp.delete();
            throw new IOException("cannot move " + tmp + " to " + target);
        }
    }
}
