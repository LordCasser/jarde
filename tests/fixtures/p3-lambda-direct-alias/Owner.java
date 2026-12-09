package probe3;

import java.util.ArrayList;
import java.util.List;

/**
 * P06 oracle target. javac emits the private static synthetic donor
 * {@code lambda$build$0(II)I} for the lambda in {@link #build}. The fixture build then
 * retargets the plain {@code invokestatic} in {@link #direct} to that same
 * owner+name+descriptor (the placeholder it referenced in source is deleted).
 * The class also declares a really-called non-synthetic overload with the same name but a
 * different descriptor, and calls a same-name same-descriptor method of another owner.
 */
public final class Owner {
    static final List<String> events = new ArrayList<String>();
    static int bodyCalls;
    static int directCalls;

    private Owner() {
    }

    static Op build(int captured) {
        return value -> {
            events.add("start:" + captured + ":" + value);
            bodyCalls++;
            return captured + value;
        };
    }

    static int direct(int captured, int value) {
        directCalls++;
        return directTarget(captured, value);
    }

    private static int directTarget(int captured, int value) {
        events.add("placeholder-must-not-run");
        return -1;
    }

    static long lambda$build$0(long a, long b) {
        events.add("overload");
        return a + b;
    }

    static int callOverload() {
        return (int) lambda$build$0(3L, 4L);
    }

    static int callOther() {
        events.add("other");
        return Other.lambda$build$0(1, 2);
    }
}
