public class TR implements AutoCloseable {
    private final String name;

    public TR(String name) {
        this.name = name;
    }

    public String use() {
        return "used:" + name;
    }

    public void close() {
        System.out.println("closed:" + name);
    }

    static String one(String n) {
        try (TR r = new TR(n)) {
            return r.use();
        }
    }

    public static void main(String[] args) {
        System.out.println(one("p"));
    }
}
