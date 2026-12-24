// SPDX-License-Identifier: GPL-3.0-only
package de.vw.mib.timer;

public interface Timer {
    public static final de.vw.mib.timer.Invoker TIMER_THREAD_INVOKER = null;
    public abstract java.lang.String getName();
    public abstract long getSystemTimeMillis();
    public abstract void setName(java.lang.String arg0);
    public abstract void start();
    public abstract void start(java.lang.Runnable arg0);
    public abstract void stop();
}
