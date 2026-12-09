import java.io.IOException;
import java.io.InputStream;

/** A stream whose `read` and `close` raise on demand. */
public class Throwing extends InputStream {
    private final boolean bodyThrows;
    private final boolean closeThrows;

    Throwing(boolean bodyThrows, boolean closeThrows) {
        this.bodyThrows = bodyThrows;
        this.closeThrows = closeThrows;
    }

    @Override
    public int read() throws IOException {
        if (bodyThrows) {
            throw new IOException("body");
        }
        return 42;
    }

    @Override
    public void close() throws IOException {
        if (closeThrows) {
            throw new IOException("close");
        }
    }
}
