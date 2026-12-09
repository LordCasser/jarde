package probe9;

public final class Switches {
    static int calls;

    private Switches() {
    }

    /** Dense keys: javac selects a tableswitch. */
    static int dense(int x) {
        return switch (x) {
            case 1 -> 10;
            case 2 -> 20;
            case 3 -> x + 30;
            default -> -1;
        };
    }

    /** Sparse keys: javac selects a lookupswitch. */
    static int sparse(int x) {
        return switch (x) {
            case 10 -> 100;
            case 1000 -> x + 7;
            case 100000 -> 1000;
            default -> 0;
        };
    }

    /** Grouped keys on one arm. */
    static int grouped(int x) {
        return switch (x) {
            case 1, 2 -> 5;
            case 3 -> x + 6;
            default -> -5;
        };
    }

    /** Negative control: an ordinary statement switch, one return per arm. */
    static int statementEachReturn(int x) {
        switch (x) {
            case 1: return 11;
            case 2: return 12;
            default: return -11;
        }
    }

    /** Negative control: an ordinary statement switch with a legal fallthrough group. */
    static int statementFallthrough(int x) {
        switch (x) {
            case 1:
            case 2: return 22;
            default: return -22;
        }
    }

    /** Negative control: an arm whose value is a call, and an arm that throws. */
    static int effect(int x) {
        return switch (x) {
            case 1 -> side();
            case 2 -> throw new IllegalStateException("arm2");
            default -> x;
        };
    }

    /** The switch's arm values share a return with the other branch of the conditional. */
    static int sharedReturn(boolean other, int x) {
        return other ? 7 : switch (x) {
            case 1 -> 10;
            case 2 -> 20;
            default -> 0;
        };
    }

    static int side() {
        calls++;
        return 99;
    }
}
