package probe10;

/** First-slice positives: one binding read once, and one binding read on two paths. */
public final class Bindings {
    static int probes;

    private Bindings() {
    }

    static int length(Object value) {
        if (value instanceof String s) {
            return s.length();
        }
        return -1;
    }

    static int twice(Object v) {
        if (v instanceof String s) {
            int a = s.length();
            if (a > 3) {
                return s.indexOf('a');
            }
            return a;
        }
        return -1;
    }
}
