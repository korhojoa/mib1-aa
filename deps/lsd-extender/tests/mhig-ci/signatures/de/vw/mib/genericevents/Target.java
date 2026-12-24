// SPDX-License-Identifier: GPL-3.0-only
package de.vw.mib.genericevents;

public interface Target {
    public abstract de.vw.mib.genericevents.GenericEvents getMainObject();
    public abstract int getTargetId();
    public abstract void gotEvent(de.vw.mib.genericevents.EventGeneric arg0) throws java.lang.Exception;
    public abstract void setTargetId(int arg0);
}
