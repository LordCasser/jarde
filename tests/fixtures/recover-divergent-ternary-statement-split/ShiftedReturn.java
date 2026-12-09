public class ShiftedReturn {
    public static Object selected(boolean trigger, int divisor) {
        System.out.print("prefix|");
        return decide(trigger) ? number(divisor) : word();
    }

    private static boolean decide(boolean trigger) {
        System.out.print("test|");
        return trigger;
    }

    private static Integer number(int divisor) {
        System.out.print("number|");
        return Integer.valueOf(74 / divisor);
    }

    private static String word() {
        System.out.print("word|");
        return "renamed";
    }
}
