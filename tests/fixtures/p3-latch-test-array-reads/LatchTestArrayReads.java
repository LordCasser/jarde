/**
 * The bottom-tested loops whose own test reads an array: a body and test sharing one block
 * ({@code sumChars}), a split latch whose test reads the array length ({@code lengthBound}) or an
 * element ({@code elementTest}), and one whose body runs before the test's read can throw
 * ({@code ranOnceThenLength}).
 */
public class LatchTestArrayReads {
    public static int sumChars(char[] chars) {
        int sum = 0;
        int i = 0;
        do {
            sum += chars[i];
            i++;
        } while (i < chars.length);
        return sum;
    }

    public static int lengthBound(int[] values) {
        int count = 0;
        int i = 0;
        do {
            if (values[i] > 0) {
                count++;
            }
            i++;
        } while (i < values.length);
        return count;
    }

    public static int elementTest(char[] chars) {
        int count = 0;
        int i = 0;
        do {
            if (chars[i] == 'x') {
                count++;
            }
            i++;
        } while (chars[i] != 0);
        return count;
    }

    public static int ranOnceThenLength(int[] values) {
        int count = 0;
        int i = 0;
        do {
            System.out.print("b");
            if (i > 100) {
                count++;
            }
            i++;
        } while (i < values.length);
        return count;
    }
}
