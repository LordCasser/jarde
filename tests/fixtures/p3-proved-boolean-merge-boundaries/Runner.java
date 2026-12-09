import java.lang.reflect.Field;
import java.lang.reflect.Method;

/** Drives one recovered control class and prints `method:input:result:calls` for each invocation. */
public final class Runner {
    public static void main(String[] args) throws Exception {
        Class<?> type = Class.forName(args[0]);
        Field counter = type.getDeclaredField(args[1]);
        Object[] inputs = {null, "s", Integer.valueOf(1), new Object()};
        String[] labels = {"null", "string", "integer", "object"};
        for (int i = 2; i < args.length; i++) {
            String[] parts = args[i].split("=");
            Method method = type.getDeclaredMethod(parts[0], Object.class);
            method.setAccessible(true);
            for (int k = 0; k < inputs.length; k++) {
                counter.setInt(null, Integer.parseInt(parts[1]));
                System.out.println(parts[0] + ":" + labels[k] + ":" + method.invoke(null, inputs[k]) + ":" + counter.getInt(null));
            }
        }
    }
}
