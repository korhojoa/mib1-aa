// SPDX-License-Identifier: GPL-3.0-only
package de.vw.mib.bap.internal.datapool;

public abstract class AbstractBAPDataPool implements de.vw.mib.bap.internal.stages.BAPStageInitializer,de.vw.mib.bap.internal.stages.BAPStageContext {
    public AbstractBAPDataPool(int arg0) {}
    public de.vw.mib.bap.internal.timer.Timer createTimer(de.vw.mib.bap.internal.stages.BAPStage arg0, de.vw.mib.bap.internal.timer.TimerNotifier arg1, long arg2, int arg3) { throw new UnsupportedOperationException(); }
    public boolean getBoolean(int arg0, boolean arg1) { throw new UnsupportedOperationException(); }
    public void initialize() { throw new UnsupportedOperationException(); }
    public final de.vw.mib.bap.internal.datapool.BAPDataPoolValueAdapter get(int arg0) { throw new UnsupportedOperationException(); }
    public final de.vw.mib.bap.functions.Property getProperty(int arg0) { throw new UnsupportedOperationException(); }
}
