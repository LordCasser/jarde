public class TailMain {
    public static void main(String[] args) {
        int[] inputs = {4, 0, 3};
        for (int n : inputs) {
            System.out.println("tail " + n + " = " + Tail.tail(n));
        }
        for (int n : inputs) {
            System.out.println("tailReturn " + n + " = " + Tail.tailReturn(n));
        }
        for (int n : inputs) {
            System.out.println("branchHandler " + n + " = " + Tail.branchHandler(n));
        }
    }
}
