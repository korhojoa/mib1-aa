// SPDX-License-Identifier: GPL-3.0-only
package org.dsi.ifc.bap;

public interface DSIBAP extends org.dsi.ifc.base.DSIBase {
    public static final int BAPSTACKSTATE_READY = 0;
    public abstract void getBAPState(int arg0);
    public abstract void request(int arg0, int arg1, int arg2, int arg3, int arg4);
    public abstract void requestByteSequence(int arg0, int arg1, int arg2, byte[] arg3);
}
