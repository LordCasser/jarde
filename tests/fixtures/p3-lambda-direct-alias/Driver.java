package probe3;

/** Observes the patched probe3.Owner: three plain calls plus factory/SAM. */
public final class Driver {
    private Driver() {
    }

    static int capture() {
        Owner.events.add("capture");
        return 10;
    }

    static void require(boolean condition, String message) {
        if (!condition) {
            throw new AssertionError(message);
        }
    }

    public static void main(String[] args) {
        Op op = Owner.build(capture());
        require(Owner.bodyCalls == 0, "donor must not run during creation: " + Owner.bodyCalls);
        require(Owner.events.toString().equals("[capture]"), "creation events: " + Owner.events);
        System.out.println("created bodyCalls=" + Owner.bodyCalls + " events=" + Owner.events);

        int direct = Owner.direct(10, 4);
        require(direct == 14, "direct result: " + direct);
        require(Owner.directCalls == 1, "direct calls: " + Owner.directCalls);
        require(Owner.bodyCalls == 1, "direct must execute the donor: " + Owner.bodyCalls);
        require(Owner.events.toString().equals("[capture, start:10:4]"), "direct events: " + Owner.events);
        System.out.println("direct result=" + direct + " bodyCalls=" + Owner.bodyCalls + " events=" + Owner.events);

        int overload = Owner.callOverload();
        require(overload == 7, "overload result: " + overload);
        require(Owner.bodyCalls == 1, "overload must not touch the donor: " + Owner.bodyCalls);
        System.out.println("overload result=" + overload + " bodyCalls=" + Owner.bodyCalls + " events=" + Owner.events);

        int other = Owner.callOther();
        require(other == 1003, "other owner result: " + other);
        require(Owner.bodyCalls == 1, "other owner must not touch the donor: " + Owner.bodyCalls);
        System.out.println("other result=" + other + " bodyCalls=" + Owner.bodyCalls + " events=" + Owner.events);

        int viaSam = op.apply(4);
        require(viaSam == 14, "SAM result: " + viaSam);
        require(Owner.bodyCalls == 2, "SAM invocation count: " + Owner.bodyCalls);
        require(Owner.events.toString().equals("[capture, start:10:4, overload, other, start:10:4]"), "final events: " + Owner.events);
        System.out.println("sam result=" + viaSam + " bodyCalls=" + Owner.bodyCalls + " events=" + Owner.events);
        System.out.println("OK");
    }
}
