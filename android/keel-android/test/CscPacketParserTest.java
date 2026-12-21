package dev.keel.android;

public class CscPacketParserTest {
    private static int passed;

    private static void check(boolean result) {
        if (!result) throw new AssertionError("case " + (passed + 1));
        passed++;
    }

    public static void main(String[] args) throws Exception {
        CscPacketParser.Packet p = CscPacketParser.parse(new byte[]{2,1,2,3,4});
        check(p.flags == 2 && p.revs == 513 && p.time == 1027);
        p = CscPacketParser.parse(new byte[]{3,9,9,9,9,9,9,-1,-1,0,-128});
        check(p.flags == 3 && p.revs == 65535 && p.time == 32768);
        check(CscPacketParser.parse(null) == null);
        check(CscPacketParser.parse(new byte[0]) == null);
        check(CscPacketParser.parse(new byte[]{1,1,2,3,4,5,6}) == null);
        check(CscPacketParser.parse(new byte[]{2,1,2,3}) == null);
        check(CscPacketParser.parse(new byte[]{3,1,2,3,4,5,6,7,8,9}) == null);
        check(!CscPacketParser.hasCadence(new byte[]{1,0}));
        check(CscPacketParser.hasCadence(new byte[]{3,0}));
        check(!CscPacketParser.hasCadence(new byte[]{2}));
        check(!CscPacketParser.hasCadence(null));
        CscPacketParser.CadenceTracker c = new CscPacketParser.CadenceTracker();
        check(c.update(65535, 65500, 0) == 0);
        check(c.update(1, 500, 524) == 2292); // 2 * 614400 / 536, truncated
        check(c.update(2, 500, 600) == 2292);
        check(c.update(3, 1524, 1524) == 600);
        check(c.update(4, 1525, 1525) == 600);
        check(c.rpmX10(4023) == 600);
        check(c.rpmX10(4024) == 0);
        check(c.update(4, 1525, 4100) == 0);

        CscPacketParser.CadenceTracker recovery = new CscPacketParser.CadenceTracker();
        check(recovery.update(0, 0, 0) == 0);
        check(recovery.update(3, 256, 250) == 0);
        // Count only the last revolution. A stale baseline produces 2400.
        check(recovery.update(4, 1024, 1000) == 800);
        System.out.println("CscPacketParserTest PASS " + passed);
    }
}
