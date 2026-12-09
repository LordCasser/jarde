package probe12;

public final class Guard {
    private Guard() {
    }

    /** Negative: a guard rewrites the restart local and jumps back to the site. */
    static int select(Object x) {
        return switch (x) {
            case String text when text.isEmpty() -> 1;
            case String text -> 4;
            default -> -1;
        };
    }
}
