// SPDX-License-Identifier: GPL-3.0-only
package org.dsi.ifc.bap;

public interface DSIBAPListener extends org.dsi.ifc.base.DSIListener {
    public abstract void bapStateStatus(int arg0, int arg1);
    public abstract void indication(int arg0, int arg1, int arg2, int arg3, int arg4);
    public abstract void indicationVoid(int arg0, int arg1, int arg2);
    public abstract void indicationByteSequence(int arg0, int arg1, int arg2, byte[] arg3);
    public abstract void indicationError(int arg0, int arg1, int arg2);
    public abstract void acknowledge(int arg0, int arg1, int arg2);
}
