package org.korho.lsdextender;

import java.util.Vector;

/**
 * Core dispatcher of the MHIG build (first-generation MIB High, docs/mhig.md).
 *
 * The MIB2 dispatcher of the same name is built around the smartphone-integration
 * target (HsmTarget), the DSI proxy API and runtime jars; none of the first two
 * exists in the MHIG HMI, so this unit has its own, smaller class. Everything
 * else in the core jar (Publisher, Config, Slog, Spawn, EventClock, CommandHandler,
 * the native app session classes) is the MIB2 source file, compiled unchanged.
 *
 * Start: boot.StartupHook (the launcher's -DextendedStartupSPI.class) runs
 * boot.CoreStart, which queues start() on an independently registered ASL target
 * of our own. No stock key target, listener or guidance stage is replaced.
 * Every entry point returns quickly and never throws into stock code. Features register a name and
 * command handlers.
 *
 * Not on this unit in this version: runtime jars ("jar" and "feature" conf lines
 * are reported and ignored), "reload", "observe", and every MIB2 feature command.
 *
 * Source level is Java 1.2 (J9 2.3, CDC Foundation 1.1): no generics, no autoboxing,
 * no varargs, no StringBuilder.
 */
public final class LsdExtender {
    private static final String SET_PREFIX = "set ";
    private static final String GET_PREFIX = "get ";
    private static final String SPAWN_PREFIX = "spawn ";
    /** Start classes of the bundled features (startFeatures). */
    private static final String[] FEATURE_STARTERS = {
        "org.korho.lsdextender.touch.KeyPanelHook",
        // Optional guidance. It is not in every bundle. It registers its
        // command handler and stays off until the conf enables
        // lsdextender.guidance.enabled. No stock class or factory is replaced.
        "org.korho.lsdextender.NativeGuidance",
    };

    /** Command handlers for the TCP feed (see CommandHandler). */
    private static final Vector commandHandlers = new Vector();
    /** "name [build banner]" of every registered feature, for the "features" reply. */
    private static final Vector featureNames = new Vector();
    private static boolean bannerDone;
    private static boolean started;

    /** Independent DSI client target, never the native key-panel target. */
    public static de.vw.mib.genericevents.Target nativeTarget() { return OwnedMhigTarget.target(); }

    private LsdExtender() {
    }

    /**
     * Called from the static initializer of every overridden stock class. The first
     * call prints core's build banner; every call names the class and the build
     * stamp of the jar it came from.
     */
    public static void announce(String className, String jarBanner) {
        printBanner();
        Slog.write(" loaded override " + className + " [" + jarBanner + "]");
    }

    private static void printBanner() {
        synchronized (LsdExtender.class) {
            if (bannerDone) {
                return;
            }
            bannerDone = true;
        }
        Slog.write(" " + Build.BANNER);
    }

    /**
     * Start the core once: the feed, the configuration report, the bundled features
     * (FEATURE_STARTERS), and the conf's spawn lines. Called by boot.CoreStart when
     * our target receives its ASL initialization event. The jar was read from
     * the card, so the card with the conf is mounted.
     */
    public static void start(String startedBy) {
        synchronized (LsdExtender.class) {
            if (started) {
                return;
            }
            started = true;
        }
        printBanner();
        Slog.write(" core started by " + startedBy);
        try {
            Publisher.start();
        } catch (Throwable t) {
            Slog.write(" publish: start failed: " + t);
        }
        String conf = Config.confPath();
        Slog.write(" config in use: " + (conf == null ? "none (defaults)" : conf));
        int ignored = Config.jarPaths().length + Config.featureNames().length;
        if (ignored > 0) {
            Slog.write(" config: " + ignored + " jar/feature line(s) ignored, this unit loads bundled features only");
        }
        startFeatures();
        try {
            Spawn.startAll();
        } catch (Throwable t) {
            Slog.write(" spawn: start failed: " + t);
        }
    }

    /**
     * Starts the bundled features: nothing the HMI loads by itself starts them.
     * Each is a Runnable with a public constructor without arguments; a class that
     * is not in the bundle is one log line.
     */
    private static void startFeatures() {
        for (int i = 0; i < FEATURE_STARTERS.length; i++) {
            String name = FEATURE_STARTERS[i];
            try {
                ((Runnable) Class.forName(name).newInstance()).run();
            } catch (ClassNotFoundException notBundled) {
                Slog.write(" feature not in this bundle: " + name);
            } catch (Throwable t) {
                Slog.write(" feature start failed: " + name + ": " + t);
            }
        }
    }

    /** Features call this from their static initializer: "name [build banner]". */
    public static void registerFeature(String nameAndBanner) {
        synchronized (featureNames) {
            featureNames.addElement(nameAndBanner);
        }
        Slog.write(" feature registered: " + nameAndBanner);
    }

    public static void registerCommands(CommandHandler h) {
        synchronized (commandHandlers) {
            commandHandlers.addElement(h);
        }
    }

    /**
     * A line from a feed client that Publisher did not handle itself ("filter",
     * "grab on", "grab off" and "app register" belong to the connection). Core
     * commands first, then the features. Runs on that connection's reader thread.
     */
    public static String command(String line) {
        line = line.trim();
        if (line.length() == 0) {
            return null;
        }
        Slog.write(" cmd: " + line);
        if (line.equals("help")) {
            return "ok core: help | set key=value | get key | features | capabilities | spawn <command>"
                + " | features answer the rest";
        }
        if (line.equals("capabilities")) {
            return "ok unit=" + Build.UNIT;
        }
        if (line.startsWith(SPAWN_PREFIX)) {
            // same runner as the conf lines; blocks this connection's reader for at most
            // the spawn timeout, other clients are unaffected
            String report = Spawn.run(line.substring(SPAWN_PREFIX.length()).trim());
            Slog.write(report);
            return "ok" + report;
        }
        if (line.startsWith(SET_PREFIX)) {
            int eq = line.indexOf('=');
            if (eq <= SET_PREFIX.length()) {
                return "err usage: set key=value";
            }
            String key = line.substring(SET_PREFIX.length(), eq).trim();
            Config.override(key, line.substring(eq + 1).trim());
            return "ok " + key + " set (until reboot)";
        }
        if (line.startsWith(GET_PREFIX)) {
            String key = line.substring(GET_PREFIX.length()).trim();
            String value = Config.get(key, null);
            return "ok " + key + "=" + (value == null ? "(unset)" : value);
        }
        if (line.equals("features")) {
            return featuresReply();
        }
        return featureCommand(line);
    }

    private static String featuresReply() {
        StringBuffer b = new StringBuffer("ok");
        synchronized (featureNames) {
            for (int i = 0; i < featureNames.size(); i++) {
                b.append(i == 0 ? " " : "; ").append((String) featureNames.elementAt(i));
            }
        }
        return b.toString();
    }

    private static String featureCommand(String line) {
        Object[] handlers;
        synchronized (commandHandlers) {
            handlers = new Object[commandHandlers.size()];
            commandHandlers.copyInto(handlers);
        }
        for (int i = 0; i < handlers.length; i++) {
            try {
                String reply = ((CommandHandler) handlers[i]).command(line);
                if (reply != null) {
                    return reply;
                }
            } catch (Throwable t) {
                return "err " + t;
            }
        }
        return "err unknown command: " + line;
    }

    /** One line in sloginfo and on the feed; never throws. */
    public static void trace(String msg) {
        Slog.write(msg);
    }

    /** Feed only, no slog: for high-rate samples (touch drags) a consumer reads live.
     *  Same "lsd-extender" prefix as every slog-mirrored line, so consumers see one shape. */
    public static void feed(String msg) {
        Publisher.publish("lsd-extender" + msg);
    }
}
