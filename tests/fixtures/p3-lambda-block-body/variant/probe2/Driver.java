package probe2;

public final class Driver {
    private Driver() {
    }

    static int capture() {
        DonorProbe.trace.add("cap");
        return 6;
    }

    static void require(boolean condition, String message) {
        if (!condition) {
            throw new AssertionError(message);
        }
    }

    public static void main(String[] args) {
        Op op = DonorProbe.make(capture());
        require(DonorProbe.runs == 0, "donor must not run during creation: " + DonorProbe.runs);
        require(DonorProbe.makes == 1, "caller statements run once: " + DonorProbe.makes);
        require(DonorProbe.trace.toString().equals("[cap]"), "creation trace: " + DonorProbe.trace);
        System.out.println("created runs=" + DonorProbe.runs + " makes=" + DonorProbe.makes + " trace=" + DonorProbe.trace);

        int first = op.apply(4);
        require(first == 34, "first result: " + first);
        require(DonorProbe.runs == 1, "first invocation count: " + DonorProbe.runs);
        require(DonorProbe.trace.toString().equals("[cap, begin:6/4, finish:28]"), "first trace: " + DonorProbe.trace);
        System.out.println("first result=" + first + " runs=" + DonorProbe.runs + " trace=" + DonorProbe.trace);

        try {
            int second = op.apply(0);
            throw new AssertionError("second call must throw, got " + second);
        } catch (IllegalStateException expected) {
            require(expected.getMessage().equals("bad:6/0"), "exception message: " + expected.getMessage());
        }
        require(DonorProbe.runs == 2, "second invocation count: " + DonorProbe.runs);
        require(DonorProbe.trace.toString().equals("[cap, begin:6/4, finish:28, begin:6/0]"), "second trace: " + DonorProbe.trace);
        System.out.println("second threw=bad:6/0 runs=" + DonorProbe.runs + " trace=" + DonorProbe.trace);
        System.out.println("OK");
    }
}
