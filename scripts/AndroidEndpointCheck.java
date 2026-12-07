import com.qingzhou.remote.ui.EndpointKt;
import java.util.Objects;

/** Compile :app:compileDebugKotlin, then run with the app's debug Kotlin classes
 * and kotlin-stdlib on the classpath: java -cp ... scripts/AndroidEndpointCheck.java */
class AndroidEndpointCheck {
    static void check(String input, boolean direct, String expected) {
        String actual = EndpointKt.serverEndpoint(input, direct);
        if (!Objects.equals(actual, expected)) {
            throw new AssertionError(input + " resolved to " + actual + ", expected " + expected);
        }
    }

    public static void main(String[] args) {
        check("node.example-tailnet.ts.net", false, "node.example-tailnet.ts.net:21116");
        check("node:21118", true, "node:21118");
        check("100.101.102.103", false, "100.101.102.103:21116");
        check("fd7a:115c:a1e0::42", false, "[fd7a:115c:a1e0::42]:21116");
        check("[fd7a:115c:a1e0::42]:21118", true, "[fd7a:115c:a1e0::42]:21118");
        check("123456789", true, null);
        check("120.220.76.234", false, "120.220.76.234:29964");
        check("node:0", true, null);
        check("user@node:21118", true, null);
        System.out.println("9 Android home/settings endpoint cases passed");
    }
}
