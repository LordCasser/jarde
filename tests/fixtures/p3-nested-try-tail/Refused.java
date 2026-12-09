public class Refused {
    static int threeLevel(int n) {
        try {
            try {
                try {
                    n = n + 1 / n;
                } catch (ArithmeticException e) {
                    n = -1;
                }
                n = n + 1;
            } catch (RuntimeException e) {
                n = -2;
            }
            n = n * 2;
        } catch (Exception e) {
            n = -9;
        }
        return n;
    }

    static int ternaryHandler(int n) {
        try {
            try {
                n = n + 1 / n;
            } catch (RuntimeException e) {
                n = -1;
            }
            n = 10 / (n - 3);
        } catch (Exception e) {
            n = n > 0 ? -9 : -8;
        }
        return n;
    }
}
