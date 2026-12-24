// SPDX-License-Identifier: GPL-3.0-only
package de.vw.mib.asl.framework.internal.framework.dsi;

public interface DSIServiceStateListener {
    public abstract void registered(java.lang.String arg0, int arg1);
    public abstract void unregistered(java.lang.String arg0, int arg1);
}
