// Same-shape variant of BooleanMergeControls: renamed owner/methods/counter, changed counter
// updates, a leading statement that shifts every BCI, and both arm polarities.
public final class PolarityProbe {
    static int taps;

    static Object tap(Object o) {
        taps = taps + 2;
        return o;
    }

    static boolean affirm(Object o) {
        taps = taps + 1;
        return tap(o) instanceof String ? true : false;
    }

    static boolean deny(Object o) {
        taps = taps - 3;
        return tap(o) instanceof String ? false : true;
    }
}
