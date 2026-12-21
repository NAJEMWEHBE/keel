package dev.keel.android;

public class RattleOracleTest {
    private static int passed;

    private static void check(boolean result) {
        if (!result) throw new AssertionError("case " + (passed + 1));
        passed++;
    }

    public static void main(String[] args) throws Exception {
        java.io.File dir = java.nio.file.Files.createTempDirectory("oracle").toFile();
        RattleOracle o = new RattleOracle(dir, "00", "00");
        check(!o.verify());
        check(o.run("x", 100) == null);
        java.io.File q = new java.io.File(dir, "libqemu_x86_64.so");
        java.io.File brain = new java.io.File(dir, "librattle_oracle.so");
        q.createNewFile();
        brain.createNewFile();
        check(!o.verify() && !o.ready());
        String empty = "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855";
        RattleOracle valid = new RattleOracle(dir, empty, empty);
        check(valid.verify() && valid.ready());
        synchronized (valid) {
            java.util.concurrent.FutureTask<Boolean> task =
                new java.util.concurrent.FutureTask<>(valid::ready);
            new Thread(task).start();
            check(task.get(1, java.util.concurrent.TimeUnit.SECONDS));
        }
        java.nio.file.Files.write(brain.toPath(), new byte[]{1});
        check(valid.run("x", 100) == null && !valid.ready());
        check(!new RattleOracle(dir, empty, "00").verify());
        java.nio.file.Files.delete(brain.toPath());
        java.nio.file.Files.delete(q.toPath());
        java.nio.file.Files.delete(dir.toPath());
        System.out.println("RattleOracleTest PASS " + passed);
    }
}
