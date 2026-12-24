// SPDX-License-Identifier: GPL-3.0-only
package de.vw.mib.timer;

public interface TimerManager {
    public abstract de.vw.mib.timer.Timer createTimer(int arg0);
    public abstract de.vw.mib.timer.Timer createTimer(int arg0, long arg1, boolean arg2, java.lang.Runnable arg3, de.vw.mib.timer.Invoker arg4);
    public abstract long getSystemTimeMillis();
}
