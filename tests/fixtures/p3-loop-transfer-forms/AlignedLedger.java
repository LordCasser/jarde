public class AlignedLedger {
    public static int reachUpdate(int count) {
        int total = 38;
        while (count > 0) {
            int adjusted = count + 1;
            try {
                total += 97 / (adjusted - 6);
            } catch (RuntimeException exception) {
                total = total - 8;
            }
            count = count - 1;
        }
        return total;
    }
}
