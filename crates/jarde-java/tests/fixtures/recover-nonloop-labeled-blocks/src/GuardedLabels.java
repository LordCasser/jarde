public class GuardedLabels {
    static int guarded(int selector) {
        int result = 100;
        try {
            outer: {
                inner: {
                    if (selector == 1) break outer;
                    if (selector == 2) break inner;
                    result += 1;
                }
                result += 10;
            }
        } catch (RuntimeException error) {
            result = -1;
        }
        return result;
    }
}
