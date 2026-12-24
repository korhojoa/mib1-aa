// SPDX-License-Identifier: GPL-3.0-only
package de.vw.mib.bap.internal.stages;

public interface BAPStageInitializer {
    public abstract de.vw.mib.bap.internal.timer.Timer createTimer(de.vw.mib.bap.internal.stages.BAPStage arg0, de.vw.mib.bap.internal.timer.TimerNotifier arg1, long arg2, int arg3);
}
