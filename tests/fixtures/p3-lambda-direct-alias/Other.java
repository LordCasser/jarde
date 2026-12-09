package probe3;

/** Different owner with an ordinary method of the same name and descriptor as Owner's donor. */
public final class Other {
    private Other() {
    }

    public static int lambda$build$0(int captured, int value) {
        return 1000 + captured + value;
    }
}
