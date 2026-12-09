package probe7;

public sealed class Base permits Alpha, Beta {
    public int size() {
        return 1;
    }
}
