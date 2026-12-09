package probe10;

public final class Driver {
    static void expect(int got, int want, String what) {
        if (got != want) {
            throw new AssertionError(what + ": got " + got + ", want " + want);
        }
    }

    public static void main(String[] args) {
        Object[] inputs = {"hello", "", "ab", "abc", "abcd", "bcde", Integer.valueOf(42), null};
        for (Object v : inputs) {
            String shown = v == null ? "null" : "\"" + v + "\"(" + v.getClass().getSimpleName() + ")";
            System.out.println(shown + " length=" + Bindings.length(v) + " twice=" + Bindings.twice(v) + " sizeOf=" + Labels.sizeOf(v) + " probes=" + Labels.probes);
        }
        expect(Bindings.length("hello"), 5, "length hit");
        expect(Bindings.length(null), -1, "length null");
        expect(Bindings.length(42), -1, "length miss");
        expect(Bindings.twice("hello"), -1, "twice long, no a");
        expect(Bindings.twice("alpha"), 0, "twice long, indexOf a");
        expect(Bindings.twice("bcde"), -1, "twice long, no a (bcde)");
        expect(Bindings.twice("ab"), 2, "twice short");
        expect(Labels.sizeOf("hi"), 4, "sizeOf hit");
        expect(Labels.sizeOf(null), -7, "sizeOf null");
        expect(Labels.probes, 10, "sizeOf ran once per call: 8 loop + 2 assertions");
        expect(Patterns.split("x", "hi"), 2, "split: both Strings");
        try { Patterns.split("x", Integer.valueOf(7)); throw new AssertionError("split must throw CCE"); } catch (ClassCastException e) { System.out.println("split distinct Integer other -> CCE"); }
        expect(Patterns.split(Integer.valueOf(7), "hi"), -1, "split: test misses, no cast");
        expect(Patterns.widen("hi"), 102, "widen: String passes both");
        try { Patterns.widen(new StringBuilder("ab")); throw new AssertionError("widen must throw CCE"); } catch (ClassCastException e) { System.out.println("widen StringBuilder hits test, cast throws CCE"); }
        expect(Patterns.widen(Integer.valueOf(1)), -1, "widen: miss");
        System.out.println("OK");
    }
}
