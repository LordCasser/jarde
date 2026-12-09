package probe6;

/** Same shape, but the `count` accessor has an observable side effect. */
public record Tock(int count, long elapsed) {
    static int reads;

    public int count() {
        reads++;
        return count;
    }
}
