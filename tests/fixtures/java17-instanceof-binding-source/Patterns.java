package probe10;

public final class Patterns {
    private Patterns() {
    }

    /** Minimal type pattern: one binding, used once. */
    static int length(Object value) {
        if (value instanceof String s) {
            return s.length();
        }
        return -1;
    }

    /** The binding is read on two separate paths. */
    static int twice(Object v) {
        if (v instanceof String s) {
            int a = s.length();
            if (a > 3) {
                return s.indexOf('a');
            }
            return a;
        }
        return -1;
    }

    /** Negated pattern: the binding flows to the fall-through side. */
    static int negated(Object v) {
        if (!(v instanceof String s)) {
            return -1;
        }
        return s.length();
    }

    /** Short-circuit: the binding is tested again in the same condition and used in the result. */
    static int shortCircuit(Object v) {
        return (v instanceof String s && s.length() > 2) ? s.length() : 0;
    }

    /** Negative control: classic instanceof on one object, explicit cast of another. */
    static int castOther(Object v) {
        Object w = v;
        if (w instanceof String) {
            return ((String) v).length() * 10;
        }
        return -1;
    }

    /** Negative control: classic instanceof and cast of the same object, no binding. */
    static int castSame(Object v) {
        if (v instanceof String) {
            return ((String) v).length() + 1000;
        }
        return -1;
    }

    /**
     * Negative control: the parameter is already `String`, so the test is a same-type `instanceof`
     * followed by a real checkcast and a stored local — byte-identical to the `Object` positive.
     * `v instanceof String s` is rejected by `-source 17` (unconditional pattern), so this path
     * keeps its ordinary presentation under the Java 17 target.
     */
    static int sameType(String v) {
        if (v instanceof String) {
            String s = (String) (Object) v;
            return s.length();
        }
        return -1;
    }

    /** Negative control: two distinct parameters, a declared cast local; Integer makes the cast throw. */
    static int split(Object tested, Object other) {
        if (tested instanceof String) {
            String cast = (String) other;
            return cast.length();
        }
        return -1;
    }

    /** Negative control: wider test, narrower cast; a StringBuilder hits the test and the cast throws. */
    static int widen(Object v) {
        if (v instanceof CharSequence) {
            String cast = (String) v;
            return cast.length() + 100;
        }
        return -1;
    }
}
