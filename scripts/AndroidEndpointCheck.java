import com.qingzhou.remote.ui.EndpointKt;
import com.qingzhou.remote.ui.VideoValuesKt;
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
        for (String accepted : new String[]{"0.5", "1", "2", "4", "8", "12", "20", "50", "100", "8.125"}) {
            int wire = VideoValuesKt.parseVideoValue(accepted, true);
            if (!accepted.equals(VideoValuesKt.mbps(wire))) throw new AssertionError(accepted);
        }
        for (String rejected : new String[]{"0.499", "100.001", "0.5001", "1e1", "", "NaN", "-1"}) {
            if (VideoValuesKt.parseVideoValue(rejected, true) != null) throw new AssertionError(rejected);
        }
        for (int px : new int[]{639, 640, 1280, 1920, 2560, 3840, 7680, 7681}) {
            Integer want = px >= 640 && px <= 7680 ? px : null;
            if (!Objects.equals(VideoValuesKt.parseVideoValue(Integer.toString(px), false), want)) throw new AssertionError(px);
        }
        System.out.println("9 Android endpoint and 25 video option cases passed");
    }
}
