package probe12;

public final class Singles {
    private Singles() {
    }

    /** First-slice shape: one type arm with a constant result, explicit default. */
    static int select(Object x) {
        return switch (x) {
            case String text -> 4;
            default -> -1;
        };
    }
}
