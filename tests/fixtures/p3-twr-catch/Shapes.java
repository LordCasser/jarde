import java.io.ByteArrayInputStream;
import java.io.IOException;
import java.io.InputStream;

/** One `catch` beside a resource header, in the shapes P3 2.11 states. */
public class Shapes {
    static int note;

    /** A `return` body: javac splits the clause's row around the `iload; ireturn` of the tail. */
    static int readReturning(byte[] data) throws IOException {
        try (InputStream in = new ByteArrayInputStream(data)) {
            return in.read();
        } catch (IOException e) {
            return -1;
        }
    }

    /** The same split with a stream the caller supplies: body and close raise on demand. */
    static int readSuppressed(InputStream in) throws IOException {
        try (InputStream r = in) {
            return r.read();
        } catch (IOException e) {
            return suppressed(e);
        }
    }

    static int suppressed(IOException e) {
        return e.getSuppressed().length;
    }

    /** A `void` body and a `void` clause body of ordinary statements. */
    static void voidBody(InputStream in) {
        try (InputStream r = in) {
            note = r.read();
        } catch (IOException e) {
            note = -1;
        }
    }

    /** A clause body of ordinary statements that returns; code follows the statement. */
    static int fallThrough(InputStream in) throws IOException {
        try (InputStream r = in) {
            note = r.read();
        } catch (IOException e) {
            note = -2;
            return note;
        }
        return note;
    }
}
