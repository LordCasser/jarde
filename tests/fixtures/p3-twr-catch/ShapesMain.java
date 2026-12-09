/** Drives `Shapes` over every path the clause's dispatch semantics state. */
public class ShapesMain {
    public static void main(String[] args) throws Exception {
        // (a) the normal value
        System.out.println(Shapes.readReturning(new byte[] {65, 0}));
        // (c) the resource's initialisation raises NPE: the clause does not catch it
        try {
            System.out.println(Shapes.readReturning(null));
        } catch (NullPointerException e) {
            System.out.println("npe");
        }
        // (b) the body raises IOException: the clause catches it
        System.out.println(Shapes.readSuppressed(new Throwing(true, false)));
        // (d) the normal path's close raises: the clause catches it, nothing suppressed
        System.out.println(Shapes.readSuppressed(new Throwing(false, true)));
        // (e) body and close both raise: the primary is caught, the close's exception suppressed
        System.out.println(Shapes.readSuppressed(new Throwing(true, true)));
        // the void body and the falling-through clause body
        Shapes.note = 0;
        Shapes.voidBody(new Throwing(true, false));
        System.out.println(Shapes.note);
        Shapes.note = 0;
        Shapes.voidBody(new Throwing(false, false));
        System.out.println(Shapes.note);
        Shapes.note = 0;
        System.out.println(Shapes.fallThrough(new Throwing(false, false)));
        Shapes.note = 0;
        System.out.println(Shapes.fallThrough(new Throwing(true, false)));
        // the refused shapes run all the same: it is the recovery that refuses them
        System.out.println(Refused.twoClauses(new Throwing(true, false)));
        System.out.println(Refused.multiCatch(new Throwing(true, false)));
        System.out.println(Refused.catchFinally(new Throwing(true, false)) + ":" + Refused.note);
        System.out.println(Refused.branchedClause(new Throwing(true, false), true));
        System.out.println(Refused.branchedClause(new Throwing(true, false), false));
    }
}
