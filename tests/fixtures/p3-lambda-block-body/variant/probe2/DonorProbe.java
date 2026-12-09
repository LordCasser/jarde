package probe2;

import java.util.ArrayList;
import java.util.List;

/** Structural variant of probe.LambdaDonor: renamed class/method/locals, new constants,
 * and two effective statements in the caller before the indy site (shifts its BCI). */
public final class DonorProbe {
    static final List<String> trace = new ArrayList<String>();
    static int runs;
    static int makes;

    private DonorProbe() {
    }

    static Op make(int base) {
        makes++;
        if (base == Integer.MIN_VALUE) {
            throw new IllegalArgumentException("unusable base");
        }
        return amount -> {
            trace.add("begin:" + base + "/" + amount);
            runs++;
            if (amount < 1) {
                throw new IllegalStateException("bad:" + base + "/" + amount);
            }
            int scaled = amount * 7;
            trace.add("finish:" + scaled);
            return base + scaled;
        };
    }
}
