/**
 * The shapes the same per-instruction rule still refuses: a test-block store whose target has no
 * place inside the condition expression — a parameter, and a field — even when the stored value is
 * an array read that the test itself consumes.
 */
public class LatchTestArrayReadRefusals {
    static char held;

    public static int storeIntoParameter(char[] chars, char slot) {
        int count = 0;
        int i = 0;
        do {
            if (chars[i] == 'x') {
                count++;
            }
            i++;
        } while ((slot = chars[i]) != 0);
        return count;
    }

    public static int storeIntoField(char[] chars) {
        int count = 0;
        int i = 0;
        do {
            if (chars[i] == 'x') {
                count++;
            }
            i++;
        } while ((held = chars[i]) != 0);
        return count;
    }
}
