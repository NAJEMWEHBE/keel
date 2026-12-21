package dev.keel.android;

public final class ButtonMapper {
    public static final int OK_BOOST = 1, LEFT = 2, RIGHT = 3, STAFF_MENU = 4, LANG_TOGGLE = 5;
    private boolean left, right;
    private long since = -1;
    private final long[] taps = new long[5];
    private int size;

    public static int map(int key) {
        switch (key) {
            case 8: case 145: case 66: case 160: case 62: return OK_BOOST;
            case 21: return LEFT;
            case 22: return RIGHT;
            case 41: return STAFF_MENU;
            case 40: return LANG_TOGGLE;
            default: return 0;
        }
    }

    public void key(int code, boolean down, long now) {
        boolean held = left && right;
        if (code == LEFT) left = down;
        if (code == RIGHT) right = down;
        if (!left || !right) since = -1;
        else if (!held) since = now;
    }

    public boolean poll(long now) {
        if (since < 0 || now - since < 5000) return false;
        since = -1;
        return true;
    }

    public boolean cornerTap(long now) {
        while (size > 0 && now - taps[0] > 3000) {
            System.arraycopy(taps, 1, taps, 0, --size);
        }
        taps[size++] = now;
        if (size < taps.length) return false;
        size = 0;
        return true;
    }
}
