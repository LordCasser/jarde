public class DivergentReturn {
    public static Object value(boolean flag) {
        return flag ? Integer.valueOf(1) : "s";
    }

    public static Object separate(boolean flag) {
        if (flag) {
            return Integer.valueOf(1);
        }
        return "s";
    }

    public static Object same(boolean flag) {
        return flag ? "left" : "right";
    }
}
