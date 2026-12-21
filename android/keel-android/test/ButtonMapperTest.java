package dev.keel.android;

public class ButtonMapperTest {
    private static int passed;

    private static void check(boolean result) {
        if (!result) throw new AssertionError("case " + (passed + 1));
        passed++;
    }

    public static void main(String[] args) throws Exception {
        for (int k : new int[]{8,145,66,160,62}) check(ButtonMapper.map(k) == 1);
        check(ButtonMapper.map(21) == 2 && ButtonMapper.map(22) == 3);
        check(ButtonMapper.map(41) == 4 && ButtonMapper.map(40) == 5);
        check(ButtonMapper.map(0) == 0);
        ButtonMapper b = new ButtonMapper();
        b.key(2,true,0);
        check(!b.poll(6000));
        b.key(3,true,6000);
        check(!b.poll(10999));
        b.key(3,true,10999);
        check(b.poll(11000));
        check(!b.poll(20000));
        b.key(3,false,20001);
        b.key(3,true,20002);
        b.key(2,false,20003);
        check(!b.poll(26000));
        for (int i=0; i<4; i++) check(!b.cornerTap(i*500));
        check(b.cornerTap(3000));
        for (int i=0; i<5; i++) check(!b.cornerTap(4000+i*800));
        check(b.cornerTap(7201));
        System.out.println("ButtonMapperTest PASS " + passed);
    }
}
