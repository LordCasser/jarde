public class RefusedReturn {
    public static Object argument(boolean flag) {
        return echo(flag ? Integer.valueOf(2) : "argument");
    }

    private static Object echo(Object value) {
        return value;
    }

    @SuppressWarnings("unchecked")
    public static <T> T genericResult(boolean flag) {
        return (T) (flag ? Integer.valueOf(3) : "signature");
    }

    public static Object targetTyped(boolean flag) {
        return flag ? (Runnable) () -> {} : "functional";
    }

    public static Object protectedReturn(boolean flag) {
        try {
            return flag ? Integer.valueOf(4) : "protected";
        } catch (RuntimeException failure) {
            return failure;
        }
    }
}
