public class Drive {
    public static void main(String[] args) {
        if (args[0].equals("DivergentReturn")) {
            for (boolean flag : new boolean[] {true, false}) {
                show(DivergentReturn.value(flag));
                show(DivergentReturn.separate(flag));
                show(DivergentReturn.same(flag));
            }
        } else {
            for (boolean trigger : new boolean[] {true, false}) {
                for (int divisor : new int[] {2, 0}) {
                    try {
                        show(ShiftedReturn.selected(trigger, divisor));
                    } catch (ArithmeticException exception) {
                        System.out.println(exception.getClass().getName());
                    }
                }
            }
        }
    }

    private static void show(Object value) {
        System.out.println(value.getClass().getName() + ":" + value);
    }
}
