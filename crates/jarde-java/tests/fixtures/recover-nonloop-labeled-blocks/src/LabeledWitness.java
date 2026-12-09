public class LabeledWitness {
    static int twoLabels(int selector) {
        int result = 100;
        outer: {
            inner: {
                if (selector == 1) break outer;
                if (selector == 2) break inner;
                result += 1;
            }
            result += 10;
        }
        return result;
    }

    static int loopLabel(int n) {
        int count = 0;
        outer:
        while (n-- > 0) {
            for (int i = 0; i < 3; ++i) {
                if (n == 1) break outer;
                ++count;
            }
        }
        return count;
    }

    static void effects(int selector) {
        outer: {
            System.out.println("outer");
            inner: {
                System.out.println("inner");
                if (selector == 1) break outer;
                System.out.println("after-first");
                if (selector == 2) break inner;
                System.out.println("after-second");
            }
            System.out.println("after-inner");
        }
        System.out.println("after-outer");
    }
}
