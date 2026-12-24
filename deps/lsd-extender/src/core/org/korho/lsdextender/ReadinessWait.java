package org.korho.lsdextender;

/** Some boot dependencies have no readiness callback. Check them every 100 ms. */
public final class ReadinessWait {
    public static final long FIRST_MS = 100L;
    private ReadinessWait() { }

    public static long next(long previous) { // NOPMD UnusedFormalParameter - Keep the existing readiness API.
        return FIRST_MS;
    }
}
