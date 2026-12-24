package org.korho.lsdextender;

import java.io.File;

/** The internal core can wait for card files without delaying native startup. */
final class StartupFiles {
    private static final String EARLY = "requires-asl=false\n", ASL = "requires-asl=true\n";
    private StartupFiles() { }

    /** Wait only on the owned startup worker, never on a native HMI callback. */
    static void awaitReady() {
        long delay = ReadinessWait.FIRST_MS;
        String reported = null;
        while (true) {
            String issue = startupIssue();
            if (issue == null) {
                if (reported != null) { Slog.write(" startup files ready " + EventClock.stamp()); }
                return;
            }
            if (!issue.equals(reported)) {
                reported = issue;
                Slog.write(" startup files waiting: " + issue + " " + EventClock.stamp());
            }
            try { Thread.sleep(delay); }
            catch (InterruptedException stopped) {
                Thread.currentThread().interrupt();
                throw new IllegalStateException("startup file wait interrupted");
            }
            delay = ReadinessWait.next(delay);
        }
    }

    /** Metadata is read without initializing the feature. Old jars keep their ASL wait. */
    static boolean requiresAsl(String className, ClassLoader loader) {
        java.io.InputStream in = null;
        try {
            String resource = className.replace('.', '/') + ".startup";
            in = loader == null ? LsdExtender.class.getResourceAsStream("/" + resource)
                : loader.getResourceAsStream(resource);
            if (in == null) { return true; }
            byte[] bytes = new byte[64];
            int n = 0, next;
            while (n < bytes.length && (next = in.read()) != -1) { bytes[n++] = (byte)next; }
            String declaration = new String(bytes, 0, n, "US-ASCII");
            if (EARLY.equals(declaration)) { return false; }
            if (!ASL.equals(declaration)) {
                throw new java.io.IOException("invalid startup declaration");
            }
        } catch (Throwable unavailable) {
            Slog.write(" feature startup declaration refused: " + className + " " + EventClock.stamp() + " " + unavailable);
        } finally {
            if (in != null) { try { in.close(); } catch (java.io.IOException ignored) { /* Read-only metadata. */ } }
        }
        return true;
    }

    private static String startupIssue() {
        try {
            String path = System.getProperty("lsdextender.conf");
            if (path == null || path.length() == 0) {
                path = Config.defaultConfPath(Config.jarDirectory(), Config.CONF_CANDIDATES);
            }
            if (path == null || !new File(path).isFile() || !new File(path).canRead()) {
                return "configuration unavailable: " + path;
            }
            // An early lookup may have cached defaults before the card appeared.
            Config.reload();
            if (Config.confPath() == null) { return "configuration unreadable: " + path; }
            return null;
        } catch (Throwable unavailable) { return "configuration unavailable: " + unavailable; }
    }

    static String archiveIssue(String path) {
        java.util.zip.ZipFile zip = null;
        try {
            zip = new java.util.zip.ZipFile(path);
            return zip.entries().hasMoreElements() ? null : "feature archive empty: " + path;
        } catch (Throwable incomplete) { return "feature archive unreadable: " + path; }
        finally {
            if (zip != null) {
                try { zip.close(); } catch (Throwable ignored) { /* Read-only descriptor. */ }
            }
        }
    }

    /** Pending core updates can be recovered without reading the card config. */
    static boolean cardArchivesIncomplete() {
        String card = Config.cardDirectory();
        if (card == null) { return false; }
        File directory = new File(card);
        String[] names = directory.list();
        if (names == null) { return false; }
        for (int i = 0; i < names.length; i++) {
            if (names[i].endsWith(".jar") && archiveIssue(new File(directory, names[i]).getPath()) != null) { return true; }
        }
        return false;
    }

}
