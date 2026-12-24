// SPDX-License-Identifier: GPL-3.0-only
package de.vw.mib.asl.framework.internal.framework.dsi;

public abstract class DSIInterceptor implements de.vw.mib.asl.framework.internal.framework.dsi.util.Constants {
    public DSIInterceptor() {}
    protected int getDSIServiceMethodId(java.lang.Class arg0, java.lang.String arg1) { throw new UnsupportedOperationException(); }
    protected int getDSIServiceMethodId(java.lang.Class arg0, java.lang.String arg1, java.lang.Class[] arg2) { throw new UnsupportedOperationException(); }
    protected org.dsi.ifc.base.DSIBase getService(de.vw.mib.genericevents.Target arg0, java.lang.Class arg1) { throw new UnsupportedOperationException(); }
    protected org.dsi.ifc.base.DSIBase getService(de.vw.mib.genericevents.Target arg0, java.lang.Class arg1, int arg2) { throw new UnsupportedOperationException(); }
    public boolean before(java.lang.String arg0, int arg1, int arg2, java.lang.Object[] arg3) { throw new UnsupportedOperationException(); }
    public void after(java.lang.String arg0, int arg1, int arg2, java.lang.Object[] arg3) { throw new UnsupportedOperationException(); }
}
