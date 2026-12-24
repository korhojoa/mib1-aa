// SPDX-License-Identifier: GPL-3.0-only
package de.vw.mib.bap.internal.dispatcher;

public interface BAPDispatcher {
    public abstract void processDatapoolChange(int arg0, int arg1, int arg2);
    public abstract de.vw.mib.bap.internal.timer.Timer createTimer(de.vw.mib.bap.internal.timer.TimerNotifier arg0, int arg1, int arg2, int arg3, long arg4);
}
