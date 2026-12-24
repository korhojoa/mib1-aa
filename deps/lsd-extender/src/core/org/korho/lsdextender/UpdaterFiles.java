package org.korho.lsdextender;

import java.io.BufferedReader;
import java.io.File;
import java.io.FileReader;
import java.io.IOException;

/**
 * The files the project updater needs on the card: the worker
 * and the agent configuration, both regular readable files. A missing store is
 * fine, the worker creates it. No execute-bit check: the card is FAT. The
 * Mender runtime is beside the card directory the bundle loaded from.
 */
final class UpdaterFiles {
    private UpdaterFiles() { }

    /** Why the updater cannot run, or null. */
    static String problem() {
        String directory = Config.directory();
        if (directory == null) { return "Project card directory is unavailable"; }
        if (menderAvailable()) {
            return readableFile(agentConfig(directory), "Update configuration");
        }
        String config = agentConfig(directory);
        if (!new File(config).isAbsolute()) { return "Update agent configuration path must be absolute: " + config; }
        String problem = readableFile(config, "Update agent configuration");
        return problem != null ? problem : readableFile(workerPath(directory), "Update worker");
    }

    /** Check the files used by the installed worker's update-status command. */
    static boolean backendReady() {
        try {
            if (problem() != null) { return false; }
            File worker = new File(workerPath(Config.directory()));
            if (!worker.isAbsolute()) { return false; }
            File runtime = worker.getParentFile();
            if (readableFile(new File(runtime, "conf/origin").getPath(), "Update origin") != null
                    || readableFile(new File(runtime, "conf/artifact-verify-key.pem").getPath(), "Update key") != null) {
                return false;
            }
            File versions = new File(runtime, "versions.conf");
            return versions.isFile() && hasVersion(versions);
        } catch (IOException failure) { return false; }
        catch (SecurityException failure) { return false; }
    }

    private static boolean hasVersion(File versions) throws IOException {
        BufferedReader reader = new BufferedReader(new FileReader(versions));
        try {
            String field = "mender-update=";
            String line;
            while ((line = reader.readLine()) != null) {
                if (line.startsWith(field) && line.length() > field.length() && line.charAt(field.length()) != '=') { return true; }
            }
            return false;
        } finally { reader.close(); }
    }

    static String agentConfig(String directory) {
        if (menderAvailable()) { return Config.menderDirectory() + "conf/mender.conf"; }
        return Config.get("lsdextender.updates.agent.config", mender() + "conf/mender.conf");
    }

    static String workerPath(String directory) {
        if (menderAvailable()) { return Config.menderDirectory() + "page.sh"; }
        return Config.get("lsdextender.updates.worker", mender() + "page.sh");
    }

    static boolean menderAvailable() {
        String mender = Config.menderDirectory();
        return mender != null
            && readableFile(mender + "page.sh", "Mender") == null
            && readableFile(mender + "conf/mender.conf", "Mender configuration") == null;
    }

    private static String mender() {
        String mender = Config.menderDirectory();
        return mender == null ? "" : mender;
    }

    private static String readableFile(String path, String label) {
        File file = new File(path);
        if (!file.isFile()) { return label + " is missing or not a regular file: " + path; }
        if (!file.canRead()) { return label + " is not readable: " + path; }
        return null;
    }
}
