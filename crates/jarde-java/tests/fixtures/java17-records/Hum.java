package probe6;

/** Same shape, but `toString` is overridden instead of generated. */
public record Hum(int count, long elapsed) {
    @Override
    public String toString() {
        return "Hum";
    }
}
