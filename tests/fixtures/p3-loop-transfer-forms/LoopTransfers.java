public class LoopTransfers {
    public static int inside(int arg0) {
        int r = 0;
        while (arg0 > 0) {
            switch (arg0 % 3) {
                case 0: r += 1; break;
                case 1: r += 2; break;
                default: r += 3;
            }
            arg0 = arg0 - 1;
        }
        return r;
    }
    public static int caught(int arg0) {
        int r = 0;
        while (arg0 > 0) {
            try { r += 24 / (arg0 - 3); } catch (RuntimeException e) { r -= 1; }
            arg0 = arg0 - 1;
        }
        return r;
    }
    public static int out(int arg0) {
        int r = 0;
        loop:
        while (arg0 > 0) {
            switch (arg0) {
                case 1: break loop;
                default: r += arg0;
            }
            arg0 = arg0 - 1;
        }
        return r;
    }
    public static int stop(int arg0) {
        int r = 0;
        while (arg0 > 0) {
            if (arg0 == 5) break;
            r += arg0;
            arg0 = arg0 - 1;
        }
        return r;
    }
    public static int skip(int[] a) {
        int r = 0;
        int i = 0;
        while (i < a.length) {
            if (a[i] > 0) continue;
            r += a[i];
            i++;
        }
        return r;
    }
    public static int nestedBreak(int n) {
        int c = 0;
        for (int i = 0; i < n; i++) {
            for (int j = 0; j < n; j++) {
                if (j > i) break;
                c++;
            }
        }
        return c;
    }
    public static void main(String[] args) {
        if (args.length > 0) {
            System.out.println(skip(null));
        } else {
            System.out.println(inside(7));
            System.out.println(inside(5));
            System.out.println(inside(1));
            System.out.println(inside(0));
            System.out.println(caught(7));
            System.out.println(caught(5));
            System.out.println(caught(3));
            System.out.println(caught(1));
            System.out.println(caught(0));
            System.out.println(out(7));
            System.out.println(out(5));
            System.out.println(out(1));
            System.out.println(out(0));
            System.out.println(stop(7));
            System.out.println(stop(5));
            System.out.println(stop(1));
            System.out.println(stop(0));
            int[] zero = new int[] {0};
            System.out.println(skip(zero));
            int[] negative = new int[] {-1, -2};
            System.out.println(skip(negative));
            int[] zeros = new int[] {0, 0};
            System.out.println(skip(zeros));
            System.out.println(skip(new int[0]));
            System.out.println(nestedBreak(3));
            System.out.println(nestedBreak(0));
        }
    }
}
