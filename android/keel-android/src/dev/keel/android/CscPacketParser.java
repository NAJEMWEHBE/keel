package dev.keel.android;

public final class CscPacketParser {
    public static final class Packet {
        public final int flags, revs, time;

        Packet(int flags, int revs, int time) {
            this.flags = flags;
            this.revs = revs;
            this.time = time;
        }
    }

    private static int u16(byte[] b, int i) {
        return (b[i] & 255) | ((b[i+1] & 255) << 8);
    }

    public static boolean hasCadence(byte[] feature) {
        return feature != null && feature.length >= 2 && (u16(feature, 0) & 2) != 0;
    }

    // Wheel-only measurements carry no usable crank sample.
    public static Packet parse(byte[] data) {
        if (data == null || data.length == 0 || (data[0] & 2) == 0) return null;
        int offset = (data[0] & 1) == 0 ? 1 : 7;
        if (data.length < offset + 4) return null;
        return new Packet(data[0] & 255, u16(data, offset), u16(data, offset+2));
    }

    public static final class CadenceTracker {
        public static final int STOP_TIMEOUT_MS = 2500;
        private int revs, time = -1, rpm;
        private long last;

        public int rpmX10(long now) {
            return now - last >= STOP_TIMEOUT_MS ? 0 : rpm;
        }

        public int update(int count, int ticks, long now) {
            int previousTime = time;
            int previousRevs = revs;
            // Even rejected samples anchor the next delta, but do not reset the stop timer.
            revs = count;
            time = ticks;
            if (previousTime < 0) return 0;
            int dt = (ticks - previousTime) & 0xffff;
            int dr = (count - previousRevs) & 0xffff;
            if (dt == 0 || dr == 0) return rpmX10(now);
            long numerator = 614400L * dr;
            if (numerator > 2500L * dt) return rpmX10(now);
            rpm = (int)(numerator / dt);
            last = now;
            return rpm;
        }
    }
}
