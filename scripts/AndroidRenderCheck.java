import com.qingzhou.remote.ui.DecoderOutputKt;
import com.qingzhou.remote.ui.DecoderSessions;
import java.util.concurrent.CountDownLatch;
import java.util.concurrent.LinkedBlockingQueue;
import java.util.concurrent.TimeUnit;
import com.qingzhou.remote.ui.RemotePointerPosition;
import kotlin.Unit;
import java.util.ArrayList;
import java.util.List;
import java.util.concurrent.locks.LockSupport;

/** Host JVM probe. Build :app:compileDebugKotlin, then run with the app's Kotlin
 * classes and kotlin-stdlib on the classpath: java -cp ... AndroidRenderCheck.java */
class AndroidRenderCheck {
    static final int TRY_AGAIN = -1, FORMAT_CHANGED = -2, BUFFERS_CHANGED = -3;

    public static void main(String[] args) throws Exception {
        checkLifecycle();
        checkRemoteInput();
        // 60-Hz input/display, eight missed vsyncs. Each new tick adds one frame.
        int[] backlog = {8};
        int ticks = 0;
        while (backlog[0] > 0 && ticks < 10) {
            backlog[0]++;
            DecoderOutputKt.pullAvailableFrames(() -> 0L, () -> {
                if (backlog[0] == 0) return false;
                backlog[0]--;
                return true;
            });
            ticks++;
        }
        require(ticks == 4 && backlog[0] == 0);
        long[] clock = {0L};
        int slow = DecoderOutputKt.pullAvailableFrames(() -> clock[0], () -> {
            clock[0] += 2_500_000L;
            return true;
        });
        require(slow == 1);
        System.out.printf("60Hz modeled, eight queued frames: caught up in %d vsyncs; 2.5ms pull allowed %d frame%n", ticks, slow);
        var waits = new ArrayList<Long>();
        var rendered = new ArrayList<Integer>();
        var replies = List.of(FORMAT_CHANGED, BUFFERS_CHANGED, 9, 7, 3, TRY_AGAIN).iterator();
        DecoderOutputKt.drainDecoderOutput(5000, timeout -> {
            waits.add(timeout);
            return replies.next();
        }, (index, show) -> {
            rendered.add(show ? index : -index);
            return Unit.INSTANCE;
        });
        require(waits.equals(List.of(5000L, 0L, 0L, 0L, 0L, 0L)));
        require(rendered.equals(List.of(9, -7, 3)));

        // Deterministic comparison. One ready output per input, then every empty
        // dequeue consumes its full requested timeout. No hardware or network time.
        int frames = 120;
        long oldWaitUs = 0;
        long[] newWaitUs = {0};
        int[] count = {0};
        for (int frame = 0; frame < frames; frame++) {
            boolean ready = true;
            int idle = 0;
            while (idle < 12) {
                if (ready) { ready = false; idle = 0; }
                else { oldWaitUs += 5000; idle++; }
            }
            int[] calls = {0};
            DecoderOutputKt.drainDecoderOutput(0, timeout -> {
                if (calls[0]++ == 0) return 0;
                newWaitUs[0] += timeout;
                return TRY_AGAIN;
            }, (index, show) -> { if (show) count[0]++; return Unit.INSTANCE; });
        }
        require(count[0] == frames && oldWaitUs == 7_200_000 && newWaitUs[0] == 0);

        var events = new ArrayList<List<Integer>>();
        var pointer = new RemotePointerPosition((x, y, kind, button, arg) ->
            events.add(List.of(x, y, kind, button, arg)));
        pointer.clickButton(1);
        pointer.scroll(1);
        require(events.isEmpty());
        pointer.reset(1920, 1080);
        pointer.scroll(1);
        pointer.sendAt(1074.8f, 861.9f, 0, 0, 0);
        pointer.clickButton(1);
        pointer.scroll(-2);
        require(events.equals(List.of(List.of(960, 540, 3, 0, 1), List.of(1074, 861, 0, 0, 0),
            List.of(1074, 861, 1, 1, 0), List.of(1074, 861, 2, 1, 0), List.of(1074, 861, 3, 0, -2))));
        System.out.printf("PASS: %d simulated outputs, cumulative empty-poll wait before/after %d/%d us%n",
                          count[0], oldWaitUs, newWaitUs[0]);
        System.out.printf("Host fake-codec elapsed for 30 ready frames, before/after: %.2f/%.2f ms%n",
                          measureDrain(false), measureDrain(true));
    }

    static void checkRemoteInput() {
        var sent = new ArrayList<String>();
        var pointer = new RemotePointerPosition((x, y, kind, button, arg) ->
            sent.add(kind + ":" + x + "," + y + ":" + button));
        var drag = new com.qingzhou.remote.ui.RemoteDrag(pointer, 8f);
        pointer.reset(200, 100);
        drag.down(12, 18, 24, 36, 10, false);
        // UP can be the only sample after DOWN. Map and clamp its final location.
        drag.move(300, 40, 600, 80, 1, 35);
        drag.up(35);
        require(sent.equals(List.of("0:24,36:0", "1:24,36:0", "0:199,80:0", "2:199,80:0")));
        sent.clear();
        drag.down(0, 0, 0, 0, 100, true);
        drag.move(-20, -10, 0, 0, 1, 160);
        drag.up(160);
        require(sent.equals(List.of("0:179,70:0")));
        sent.clear();
        drag.down(0, 0, 0, 0, 200, true);
        drag.move(-20, -10, 0, 0, 1, 650);
        drag.cancel();
        drag.cancel();
        require(sent.equals(List.of("1:179,70:0", "0:159,60:0", "2:159,60:0")));
        sent.clear();
        var keys = new com.qingzhou.remote.ui.RemoteKeyboard((vk, down) -> {
            sent.add(vk + (down ? "+" : "-")); return Unit.INSTANCE;
        }, text -> { sent.add(text); return Unit.INSTANCE; });
        keys.commit("中文🙂");
        keys.commit("\n");
        keys.tap(8);
        keys.setModifiers(java.util.Set.of(17));
        keys.commit("c");
        keys.setModifiers(java.util.Set.of());
        keys.handle(113, 0); // physical Ctrl + C
        keys.handle(31, 0);
        keys.handle(31, 1);
        keys.release();
        require(sent.equals(List.of("中文🙂", "13+", "13-", "8+", "8-", "17+", "67+", "67-", "17-",
            "17+", "67+", "67-", "17-")));
        System.out.println("PASS: direct drag final coordinates, relative move/drag/cancel, Unicode, Enter, Backspace, soft/physical Ctrl+C");
    }

    static void checkLifecycle() throws Exception {
        var sessions = new DecoderSessions();
        var events = new LinkedBlockingQueue<String>();
        var resumeOld = new CountDownLatch(1);
        kotlin.jvm.functions.Function1<DecoderSessions.Run, Unit> decoder = run -> {
            String size = run.getWidth() + "x" + run.getHeight();
            events.add("open " + size);
            try {
                if (run.getWidth() == 640) resumeOld.await(5, TimeUnit.SECONDS);
                while (run.getActive()) {
                    var frame = run.nextFrame();
                    if (frame != null && run.getActive()) events.add("frame " + frame[4]);
                }
            } catch (InterruptedException e) {
                throw new AssertionError(e);
            } finally {
                events.add("close " + size);
            }
            return Unit.INSTANCE;
        };
        try {
            sessions.attach(decoder);
            sessions.start(640, 480);
            expect(events, "open 640x480");
            sessions.submit(new byte[]{0, 0, 1, 0x41, 1});
            sessions.start(1280, 720);
            sessions.submit(new byte[]{0, 0, 1, 0x65, 2}); // only IDR of the new size
            resumeOld.countDown();
            expect(events, "close 640x480", "open 1280x720", "frame 2");
            sessions.stop();
            sessions.start(1280, 720);
            sessions.submit(new byte[]{0, 0, 1, 0x65, 3});
            expect(events, "close 1280x720", "open 1280x720", "frame 3");
            sessions.detach(() -> { events.add("release surface"); return Unit.INSTANCE; });
            sessions.submit(new byte[]{0, 0, 1, 0x65, 4}); // queued before surface recreation
            for (int i = 5; i < 20; i++) {
                require(sessions.hasCapacity());
                sessions.submit(new byte[]{0, 0, 1, 0x41, (byte)i});
            }
            require(!sessions.hasCapacity());
            sessions.attach(decoder);
            expect(events, "close 1280x720", "release surface", "open 1280x720");
            for (int i = 4; i < 20; i++) expect(events, "frame " + i);
            require(sessions.hasCapacity());
        } finally {
            resumeOld.countDown();
            sessions.stop();
        }
        expect(events, "close 1280x720");
        System.out.println("PASS: resize preserves sole IDR, stop/start reopens, surface release precedes reattach");
    }

    static void expect(LinkedBlockingQueue<String> events, String... expected) throws InterruptedException {
        for (String event : expected) {
            String next = events.poll(10, TimeUnit.SECONDS);
            if (!event.equals(next)) throw new AssertionError("expected " + event + ", got " + next);
        }
    }

    static double measureDrain(boolean revised) {
        long start = System.nanoTime();
        for (int frame = 0; frame < 30; frame++) {
            FakeOutput codec = new FakeOutput();
            if (revised) {
                DecoderOutputKt.drainDecoderOutput(0, codec::dequeue, (index, show) -> Unit.INSTANCE);
            } else {
                int idle = 0;
                while (idle < 12) {
                    if (codec.dequeue(5000) == TRY_AGAIN) idle++;
                    else idle = 0;
                }
            }
        }
        return (System.nanoTime() - start) / 1_000_000d;
    }

    static class FakeOutput {
        boolean ready = true;

        int dequeue(long waitUs) {
            if (ready) { ready = false; return 0; }
            if (waitUs > 0) LockSupport.parkNanos(waitUs * 1000);
            return TRY_AGAIN;
        }
    }

    static void require(boolean condition) {
        if (!condition) throw new AssertionError();
    }
}
