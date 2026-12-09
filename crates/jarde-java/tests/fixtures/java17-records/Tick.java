package probe6;

/** Same shape, but the canonical constructor has an observable side effect. */
public record Tick(int count, long elapsed) {
    static int constructions;

    public Tick {
        constructions++;
    }
}
