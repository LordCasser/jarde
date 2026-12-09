package probe9;

public final class Driver {
    static int checks;

    static void expect(int got, int want, String what) {
        if (got != want) {
            throw new AssertionError(what + ": got " + got + ", want " + want);
        }
        checks++;
    }

    public static void main(String[] args) {
        int[] inputs = {0, 1, 2, 3, 4, 10, 1000, 100000, -1};
        for (int x : inputs) {
            System.out.println("x=" + x + " C.dense=" + Consts.dense(x) + " C.sparse=" + Consts.sparse(x) + " C.grouped=" + Consts.grouped(x));
        }
        expect(Consts.dense(1), 10, "C dense 1");
        expect(Consts.dense(2), -20, "C dense 2");
        expect(Consts.dense(3), 300, "C dense 3");
        expect(Consts.dense(7), -1, "C dense default");
        expect(Consts.sparse(10), 100, "C sparse 10");
        expect(Consts.sparse(1000), 100000, "C sparse 1000");
        expect(Consts.sparse(100000), 7, "C sparse 100000");
        expect(Consts.sparse(7), 0, "C sparse default");
        expect(Consts.grouped(1), 5, "C grouped 1");
        expect(Consts.grouped(2), 5, "C grouped 2");
        expect(Consts.grouped(3), 6, "C grouped 3");
        expect(Consts.grouped(9), -5, "C grouped default");
        for (int x = 0; x <= 3; x++) {
            System.out.println("x=" + x + " C.coDefault=" + Consts.coDefault(x));
        }
        expect(Consts.coDefault(0), 20, "C coDefault default");
        expect(Consts.coDefault(1), 10, "C coDefault 1");
        expect(Consts.coDefault(2), 20, "C coDefault 2");
        expect(Consts.coDefault(3), 20, "C coDefault 3");
        for (int x : inputs) {
            System.out.println("x=" + x + " dense=" + Switches.dense(x) + " sparse=" + Switches.sparse(x) + " grouped=" + Switches.grouped(x)
                + " each=" + Switches.statementEachReturn(x) + " fall=" + Switches.statementFallthrough(x));
        }
        expect(Switches.dense(1), 10, "dense 1");
        expect(Switches.dense(2), 20, "dense 2");
        expect(Switches.dense(3), 33, "dense 3");
        expect(Switches.dense(7), -1, "dense default");
        expect(Switches.sparse(10), 100, "sparse 10");
        expect(Switches.sparse(1000), 1007, "sparse 1000");
        expect(Switches.sparse(100000), 1000, "sparse 100000");
        expect(Switches.sparse(7), 0, "sparse default");
        expect(Switches.grouped(1), 5, "grouped 1");
        expect(Switches.grouped(2), 5, "grouped 2");
        expect(Switches.grouped(3), 9, "grouped 3");
        expect(Switches.grouped(9), -5, "grouped default");
        expect(Switches.statementEachReturn(1), 11, "each 1");
        expect(Switches.statementFallthrough(1), 22, "fall 1");
        expect(Switches.statementFallthrough(2), 22, "fall 2");

        int before = Switches.calls;
        expect(Switches.effect(1), 99, "effect call arm");
        expect(Switches.calls - before, 1, "effect call arm ran side() once");
        expect(Switches.effect(5), 5, "effect default");
        expect(Switches.calls - before, 1, "default arm did not run side()");
        try {
            Switches.effect(2);
            throw new AssertionError("effect(2) must throw");
        } catch (IllegalStateException expected) {
            expect(expected.getMessage().equals("arm2") ? 1 : 0, 1, "effect throw arm message");
        }
        expect(Switches.calls - before, 1, "throw arm did not run side()");
        int[] sharedKeys = {1, 2, 9};
        int[] sharedValues = {10, 20, 0};
        for (int i = 0; i < sharedKeys.length; i++) {
            int x = sharedKeys[i];
            int other = Switches.sharedReturn(true, x);
            int arm = Switches.sharedReturn(false, x);
            expect(other, 7, "sharedReturn true " + x);
            expect(arm, sharedValues[i], "sharedReturn false " + x);
            System.out.println("x=" + x + " sharedReturn(true)=" + other + " sharedReturn(false)=" + arm);
        }
        System.out.println("checks=" + checks);
        System.out.println("OK");
    }
}
