package p6;

public class Nest {
    public static sealed class Inner permits p6.Nest.X {}
    static final class X extends Inner {}
}
