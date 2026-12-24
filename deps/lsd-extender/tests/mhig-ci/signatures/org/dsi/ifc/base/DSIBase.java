// SPDX-License-Identifier: GPL-3.0-only
package org.dsi.ifc.base;

public interface DSIBase {
    public abstract void setNotification(int[] arg0, org.dsi.ifc.base.DSIListener arg1);
    public abstract void setNotification(int arg0, org.dsi.ifc.base.DSIListener arg1);
    public abstract void setNotification(org.dsi.ifc.base.DSIListener arg0);
    public abstract void clearNotification(int[] arg0, org.dsi.ifc.base.DSIListener arg1);
    public abstract void clearNotification(int arg0, org.dsi.ifc.base.DSIListener arg1);
    public abstract void clearNotification(org.dsi.ifc.base.DSIListener arg0);
}
