// SPDX-License-Identifier: GPL-3.0-only
package de.vw.mib.bap.internal.stages;

public interface BAPStage {
    public abstract de.vw.mib.bap.datatypes.BAPEntity init(de.vw.mib.bap.internal.stages.BAPStageInitializer arg0);
    public abstract void process(int arg0);
}
