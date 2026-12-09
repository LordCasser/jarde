package probe10;

/** Same shape, renamed, other constants, and a side effect before the test (shifts BCIs). */
public final class Labels {
    static int probes;

    private Labels() {
    }

    static int sizeOf(Object item) {
        probes++;
        if (item instanceof String text) {
            return text.length() * 2;
        }
        return -7;
    }
}
