import java.io.IOException;
import java.io.InputStream;

/** One `catch` beside a resource header, in the shapes P3 2.11 refuses. */
public class Refused {
    static int note;

    /** Two clauses: two handlers, refused. */
    static int twoClauses(InputStream in) {
        try (InputStream r = in) {
            return r.read();
        } catch (IOException e) {
            return -1;
        } catch (RuntimeException e) {
            return -2;
        }
    }

    /** One multi-catch clause: two types, refused. */
    static int multiCatch(InputStream in) {
        try (InputStream r = in) {
            return r.read();
        } catch (IOException | RuntimeException e) {
            return -1;
        }
    }

    /** A clause and a `finally`: the three-clause form, refused. */
    static int catchFinally(InputStream in) {
        try (InputStream r = in) {
            return r.read();
        } catch (IOException e) {
            return -1;
        } finally {
            note = -3;
        }
    }

    /** A clause body with a branch, refused. */
    static int branchedClause(InputStream in, boolean flag) {
        try (InputStream r = in) {
            return r.read();
        } catch (IOException e) {
            if (flag) {
                return -1;
            }
            return -2;
        }
    }
}
