public class Tail {
    static int tail(int n) {
        try {
            try {
                n = n + 1 / n;
            } catch (RuntimeException e) {
                n = -1;
            }
            n = 10 / (n - 3);
        } catch (Exception e) {
            n = -9;
        }
        return n;
    }

    static int tailReturn(int n) {
        try {
            try {
                n = n + 1 / n;
            } catch (RuntimeException e) {
                n = -1;
            }
            return 10 / (n - 3);
        } catch (Exception e) {
            n = -9;
        }
        return n;
    }

    static int branchHandler(int n) {
        try {
            try {
                n = n + 1 / n;
            } catch (RuntimeException e) {
                n = -1;
            }
            n = 10 / (n - 3);
        } catch (Exception e) {
            if (n > 0) {
                n = -9;
            } else {
                n = -8;
            }
        }
        return n;
    }
}
