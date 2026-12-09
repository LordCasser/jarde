public class ShiftedMarks {
    static int choose(int mark) {
        int score = 40;
        System.out.print(mark);
        System.out.print(':');
        outer: {
            inner: {
                if (mark == 3) break outer;
                if (mark == 5) break inner;
                score += 4;
            }
            score += 7;
        }
        return score;
    }

    static int spin(int limit) {
        int tally = 0;
        lap:
        while (limit-- > 0) {
            for (int step = 0; step < 3; ++step) {
                if (limit == 1) break lap;
                ++tally;
            }
        }
        return tally;
    }

    static void marks(int mark) {
        outer: {
            System.out.println("west");
            inner: {
                System.out.println("east");
                if (mark == 3) break outer;
                System.out.println("after-west");
                if (mark == 5) break inner;
                System.out.println("after-east");
            }
            System.out.println("after-pair");
        }
        System.out.println("tail");
    }
}
