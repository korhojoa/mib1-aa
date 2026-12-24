// SPDX-License-Identifier: GPL-3.0-only
package de.vw.mib.extstartup.spi;

public interface ExtendedStartupSPI {
    public abstract void addBootResumeListener(de.vw.mib.extstartup.spi.StartupResumeListener arg0);
    public abstract boolean isResumeFromSnapshotBoot();
    public abstract boolean isSnapshotBoot();
    public abstract boolean providesExtendedBootSupport();
    public abstract void readyToMakeSnaphot();
    public abstract void setSnapshotCorrupted();
}
