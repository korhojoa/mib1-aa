// SPDX-License-Identifier: GPL-3.0-only
package de.vw.mib.genericevents;

public interface EventDispatcherHSM extends de.vw.mib.genericevents.EventSender {
    public abstract de.vw.mib.genericevents.Target getTarget(int arg0);
    public abstract de.vw.mib.genericevents.TaskInterface getTask(int arg0) throws de.vw.mib.genericevents.GenericEventException;
    public abstract de.vw.mib.genericevents.TaskInterface getTask(java.lang.String arg0);
    public abstract void registerTarget(int arg0, de.vw.mib.genericevents.Target arg1, java.lang.String arg2) throws java.lang.Exception;
    public abstract void registerTarget(int arg0, de.vw.mib.genericevents.Target arg1, java.lang.String arg2, boolean arg3) throws java.lang.Exception;
    public abstract int registerTarget(de.vw.mib.genericevents.Target arg0) throws java.lang.Exception;
    public abstract int registerTarget(de.vw.mib.genericevents.Target arg0, java.lang.String arg1) throws java.lang.Exception;
    public abstract void sendSafe(de.vw.mib.genericevents.EventGeneric arg0);
    public abstract void unregisterTarget(int arg0) throws java.lang.Exception;
    public abstract void unregisterTarget(int arg0, boolean arg1) throws java.lang.Exception;
}
