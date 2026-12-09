package probe9;

/** First-slice shape: every arm is an int constant — dense (tableswitch), sparse (lookupswitch),
 * a grouped key list, and its own default arm. No arithmetic, no call, no throw. */
public final class Consts {
    private Consts() {
    }

    static int dense(int x) {
        return switch (x) {
            case 1 -> 10;
            case 2 -> -20;
            case 3 -> 300;
            default -> -1;
        };
    }

    static int sparse(int x) {
        return switch (x) {
            case 10 -> 100;
            case 1000 -> 100_000;
            case 100000 -> 7;
            default -> 0;
        };
    }

    static int grouped(int x) {
        return switch (x) {
            case 1, 2 -> 5;
            case 3 -> 6;
            default -> -5;
        };
    }

    /** `case 2` shares the default's physical target: javac merges both into one arm. */
    static int coDefault(int x) {
        return switch (x) {
            case 1: yield 10;
            case 2: default: yield 20;
        };
    }
}
