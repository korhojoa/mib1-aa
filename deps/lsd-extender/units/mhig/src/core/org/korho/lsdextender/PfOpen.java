package org.korho.lsdextender;

/**
 * MHIG counterpart of the MIB2 PfOpen: the packet filter of this unit is left as
 * the firmware sets it up, and nothing is executed.
 *
 * Read from the unit's /etc/pf.conf (efs-system.img of MHIG_EU_VW_K1550_MU0407):
 * "set skip on lo0" (a program on the unit reaches the feed on 127.0.0.1 with no
 * rule), and "pass in quick on $dbg_if from any to ($dbg_if) flags S/SA keep
 * state" (every TCP port is open on the debug Ethernet interface en0). The MIB2
 * monitor waits for a ruleset that contains the EXLAP rule; this unit has no such
 * rule, so that monitor would start pfctl every two seconds for as long as the HMI
 * runs. The shared Publisher calls keepOpen() when lsdextender.publish.pf is true
 * (its default); here that call only writes one log line.
 */
public final class PfOpen {
    private static boolean reported;

    private PfOpen() {
    }

    public static synchronized void keepOpen(int port) {
        if (reported) {
            return;
        }
        reported = true;
        Slog.write(" pf: ruleset of this unit left unchanged for tcp port " + port
            + " (loopback is not filtered, the debug interface passes tcp)");
    }
}
