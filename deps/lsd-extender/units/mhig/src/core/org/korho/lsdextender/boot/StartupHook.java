package org.korho.lsdextender.boot;

import de.vw.mib.extstartup.spi.ExtendedStartupSPI;
import de.vw.mib.extstartup.spi.StartupResumeListener;

/**
 * Entry point of lsd-extender on the MHIG without a shadowed stock class. Same
 * class name as on MIB2, so the launcher flag is the same:
 * -DextendedStartupSPI.class=org.korho.lsdextender.boot.StartupHook. The MHIG
 * MIBMain loads it with Class.forName and newInstance on its main thread before
 * any bundle starts.
 *
 * The answers are those of the firmware's own unused implementation (every
 * boolean false, every void method does nothing), so the HMI takes its normal
 * start path. The constructor only starts CoreStart's thread and returns.
 *
 * MIBMain only catches ClassNotFound, IllegalAccess and Instantiation exceptions
 * around newInstance(), so nothing here may throw.
 *
 * Source level is Java 1.2 (J9 2.3, CDC Foundation 1.1).
 */
public final class StartupHook implements ExtendedStartupSPI {
    public StartupHook() {
        try {
            CoreStart.boot();
        } catch (Throwable t) {
            try {
                System.err.println("[lsd-extender] StartupHook failed, HMI starts as stock: " + t
                    + " wall_ms=" + System.currentTimeMillis());
            } catch (Throwable ignored) {
                // nothing left to try
            }
        }
    }

    public void addBootResumeListener(StartupResumeListener listener) {
        // no snapshot boot, so never a resume to report
    }

    public boolean isResumeFromSnapshotBoot() {
        return false;
    }

    /** Always false: the stock start sequence. */
    public boolean isSnapshotBoot() {
        return false;
    }

    public boolean providesExtendedBootSupport() {
        return false;
    }

    public void readyToMakeSnaphot() {
        // only called on the snapshot path, which this class never selects
    }

    public void setSnapshotCorrupted() {
        // only called on the snapshot path, which this class never selects
    }
}
