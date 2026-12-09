package probe;

import java.util.ArrayList;
import java.util.List;

/**
 * 5.2 oracle target. The lambda body is a javac-generated private static synthetic donor
 * ({@code lambda$build$N}) holding ordered side effects, a local computation, a throwing
 * branch and a return. Capture is evaluated by the caller before the indy creation site.
 */
public final class LambdaDonor {
    static final List<String> events = new ArrayList<String>();
    static int bodyCalls;

    private LambdaDonor() {
    }

    static IntAction build(int captured) {
        return value -> {
            events.add("start:" + captured + ":" + value);
            bodyCalls++;
            if (value < 0) {
                throw new IllegalStateException("negative:" + captured + ":" + value);
            }
            int doubled = value * 2;
            events.add("end:" + doubled);
            return captured + doubled;
        };
    }
}
