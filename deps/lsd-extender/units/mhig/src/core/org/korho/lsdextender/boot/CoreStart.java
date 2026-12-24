package org.korho.lsdextender.boot;

import de.vw.mib.asl.framework.internal.framework.ServiceManager;
import org.korho.lsdextender.OwnedMhigTarget;
import org.korho.lsdextender.Slog;

/** Background framework readiness, followed by independently queued ASL startup. */
public final class CoreStart implements Runnable {
    private static long bootMs = -1L;
    private static boolean booted;
    private static final boolean MIRROR = Boolean.getBoolean("lsdextender.hooks.stderr");
    private CoreStart() { }

    public static void log(String message) {
        long now = System.currentTimeMillis();
        String line = " hooks: " + message + " boot_ms=" + (bootMs < 0 ? -1 : now - bootMs) + " wall_ms=" + now;
        if (MIRROR) {
            // Bench diagnostic (-Dlsdextender.hooks.stderr=true): every startup line also
            // on stderr, where the bench HMI log collects it.
            try {
                System.err.println("[lsd-extender]" + line);
            } catch (Throwable ignored) { /* stderr may be closed on the unit */ }
        }
        try {
            Slog.write(line);
        } catch (Throwable failed) {
            // A log failure must not affect native startup, but it must be
            // visible: write it to stderr.
            try {
                System.err.println("[lsd-extender]" + line + " (slog failed: " + failed + ")");
            } catch (Throwable ignored) { /* nothing left to try */ }
        }
    }

    static synchronized void boot() {
        if (booted) { return; }
        booted = true; bootMs = System.currentTimeMillis();
        try {
            System.err.println("[lsd-extender] hooks: StartupHook constructed wall_ms=" + bootMs);
        } catch (Throwable ignored) { /* stderr may be closed on the unit */ }
        log("StartupHook constructed by MIBMain");
        try {
            Thread worker = new Thread(new CoreStart(), "lsd-extender-boot");
            worker.setDaemon(true); worker.start();
        } catch (Throwable failed) { log("own startup failed: " + failed); }
    }

    public void run() {
        long delay = 100L;
        boolean reported = false;
        while (true) {
            try {
                if (ServiceManager.dsiServiceLocator != null && OwnedMhigTarget.start()) {
                    log("own MHIG target queued; stock key target unchanged"); return;
                }
            } catch (Throwable unavailable) {
                if (!reported) { reported = true; log("own MHIG startup waiting: " + unavailable); }
            }
            try { Thread.sleep(delay); }
            catch (InterruptedException stopped) { Thread.currentThread().interrupt(); return; }
            delay = Math.min(5000L, delay * 2);
        }
    }
}
