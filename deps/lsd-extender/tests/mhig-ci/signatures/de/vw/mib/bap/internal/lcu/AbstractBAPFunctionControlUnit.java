// SPDX-License-Identifier: GPL-3.0-only
package de.vw.mib.bap.internal.lcu;

public abstract class AbstractBAPFunctionControlUnit extends de.vw.mib.bap.internal.lcu.AbstractBAPLogicalControlUnit {
    public AbstractBAPFunctionControlUnit(java.lang.String arg0) { super(arg0); }
    public final void initialize() throws java.lang.Exception { throw new UnsupportedOperationException(); }
    public abstract de.vw.mib.bap.internal.datapool.AbstractBAPDataPool getContextDataPool();
    public final void error(int arg0, int arg1, java.lang.String arg2) { throw new UnsupportedOperationException(); }
}
