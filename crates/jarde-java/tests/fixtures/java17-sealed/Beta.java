package probe7;

public final class Beta extends Base {
    private final int extra;

    public Beta(int extra) {
        this.extra = extra;
    }

    @Override
    public int size() {
        return 20 + extra;
    }
}
