package probe;

/**
 * Observes the recovered {@code probe.LambdaDonor}. The capture expression is this driver's
 * argument evaluation, so it runs once at the creation site before the lambda exists.
 */
public final class Driver {
    private Driver() {
    }

    static int capture() {
        LambdaDonor.events.add("capture");
        return 10;
    }

    static void require(boolean condition, String message) {
        if (!condition) {
            throw new AssertionError(message);
        }
    }

    public static void main(String[] args) {
        IntAction action = LambdaDonor.build(capture());
        require(LambdaDonor.bodyCalls == 0, "donor must not run during creation: " + LambdaDonor.bodyCalls);
        require(LambdaDonor.events.toString().equals("[capture]"), "creation events: " + LambdaDonor.events);
        System.out.println("created bodyCalls=" + LambdaDonor.bodyCalls + " events=" + LambdaDonor.events);

        int first = action.apply(4);
        require(first == 18, "first result: " + first);
        require(LambdaDonor.bodyCalls == 1, "first invocation count: " + LambdaDonor.bodyCalls);
        require(LambdaDonor.events.toString().equals("[capture, start:10:4, end:8]"), "first events: " + LambdaDonor.events);
        System.out.println("first result=" + first + " bodyCalls=" + LambdaDonor.bodyCalls + " events=" + LambdaDonor.events);

        try {
            int second = action.apply(-2);
            throw new AssertionError("second call must throw, got " + second);
        } catch (IllegalStateException expected) {
            require(expected.getMessage().equals("negative:10:-2"), "exception message: " + expected.getMessage());
        }
        require(LambdaDonor.bodyCalls == 2, "second invocation count: " + LambdaDonor.bodyCalls);
        require(LambdaDonor.events.toString().equals("[capture, start:10:4, end:8, start:10:-2]"), "second events: " + LambdaDonor.events);
        System.out.println("second threw=negative:10:-2 bodyCalls=" + LambdaDonor.bodyCalls + " events=" + LambdaDonor.events);
        System.out.println("OK");
    }
}
