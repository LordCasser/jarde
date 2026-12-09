package probe12;

public final class NullArm {
    private NullArm() {
    }

    /** Negative: a `case null` arm dispatches on key -1 and is not the single-type shape. */
    static int select(Object x) {
        return switch (x) {
            case null -> 2;
            case String text -> 4;
            default -> -1;
        };
    }
}
