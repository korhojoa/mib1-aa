// SPDX-License-Identifier: GPL-3.0-only
package de.vw.mib.genericevents;

public abstract class AbstractTarget implements de.vw.mib.genericevents.Target {
    public AbstractTarget() {}
    public AbstractTarget(de.vw.mib.genericevents.GenericEvents arg0) {}
    public AbstractTarget(de.vw.mib.genericevents.GenericEvents arg0, int arg1) {}
    public AbstractTarget(de.vw.mib.genericevents.GenericEvents arg0, int arg1, java.lang.String arg2) throws java.lang.Exception {}
    public final de.vw.mib.genericevents.EventDispatcherHSM getEventDispatcher() { throw new UnsupportedOperationException(); }
    public final de.vw.mib.genericevents.EventFactory getEventFactory() { throw new UnsupportedOperationException(); }
    public final de.vw.mib.genericevents.GenericEvents getMainObject() { throw new UnsupportedOperationException(); }
    public final int getTargetId() { throw new UnsupportedOperationException(); }
    public final void register(de.vw.mib.genericevents.GenericEvents arg0) throws java.lang.Exception { throw new UnsupportedOperationException(); }
    public final void register(de.vw.mib.genericevents.GenericEvents arg0, int arg1, java.lang.String arg2) throws java.lang.Exception { throw new UnsupportedOperationException(); }
    public final void send(int arg0, int arg1, int arg2) throws de.vw.mib.genericevents.GenericEventException { throw new UnsupportedOperationException(); }
    public final void send(de.vw.mib.genericevents.EventGeneric arg0) throws de.vw.mib.genericevents.GenericEventException { throw new UnsupportedOperationException(); }
    public final void sendSafe(de.vw.mib.genericevents.EventGeneric arg0) { throw new UnsupportedOperationException(); }
    public final void setTargetId(int arg0) { throw new UnsupportedOperationException(); }
    public void signal(int arg0, int arg1) { throw new UnsupportedOperationException(); }
    public final void stopTimer(de.vw.mib.genericevents.EventGeneric arg0) { throw new UnsupportedOperationException(); }
    public final void stopTimer(int arg0) { throw new UnsupportedOperationException(); }
    public java.lang.String toString() { throw new UnsupportedOperationException(); }
    public final de.vw.mib.log4mib.LogMessage error() { throw new UnsupportedOperationException(); }
    public final void error(java.lang.String arg0) { throw new UnsupportedOperationException(); }
    public final void error(java.lang.String arg0, int arg1) { throw new UnsupportedOperationException(); }
    public final void error(java.lang.String arg0, java.lang.String arg1) { throw new UnsupportedOperationException(); }
    public final void error(java.lang.Throwable arg0) { throw new UnsupportedOperationException(); }
    public final void normal(java.lang.String arg0) { throw new UnsupportedOperationException(); }
    public final void normal(java.lang.String arg0, int arg1) { throw new UnsupportedOperationException(); }
    public final void normal(java.lang.String arg0, java.lang.String arg1) { throw new UnsupportedOperationException(); }
    public final de.vw.mib.log4mib.LogMessage trace() { throw new UnsupportedOperationException(); }
    public void trace(java.lang.String arg0) { throw new UnsupportedOperationException(); }
    public final void trace(java.lang.String arg0, int arg1) { throw new UnsupportedOperationException(); }
    public final void trace(java.lang.String arg0, java.lang.String arg1) { throw new UnsupportedOperationException(); }
}
