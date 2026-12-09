public class CatchQuotedReturn {
    // Value-returning method whose try body returns cleanly while the catch handler's
    // three-arm return join stays quoted at its `ireturn`. Stripping the quote leaves
    // an empty catch clause that falls off the end (rejected by javac for missing return),
    // exercising the `!completes_normally` completion gate of the failure closure.
    public static int compute(int x, int y) {
        try {
            if (x == 0) {
                throw new NumberFormatException("n");
            }
            return 0;
        } catch (NumberFormatException e) {
            return (y == 0) ? 1 : (y == 1) ? 2 : 3;
        }
    }
}
