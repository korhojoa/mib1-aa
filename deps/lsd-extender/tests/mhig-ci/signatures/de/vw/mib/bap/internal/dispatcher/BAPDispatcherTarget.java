// SPDX-License-Identifier: GPL-3.0-only
package de.vw.mib.bap.internal.dispatcher;

public final class BAPDispatcherTarget extends de.vw.mib.genericevents.AbstractTarget implements de.vw.mib.bap.internal.dispatcher.BAPDispatcher,de.vw.mib.event.consumer.BAPSystemEventConsumer,org.dsi.ifc.bap.DSIBAPListener,de.vw.mib.bap.internal.dispatcher.BAPEventConstants,de.vw.mib.asl.framework.internal.framework.dsi.DSIServiceStateListener {
    public BAPDispatcherTarget() {}
    public void initialize(de.vw.mib.genericevents.GenericEvents arg0, java.util.ArrayList arg1) throws java.lang.Exception { throw new UnsupportedOperationException(); }
    public void acknowledge(int arg0, int arg1, int arg2) { throw new UnsupportedOperationException(); }
    public void bapStateStatus(int arg0, int arg1) { throw new UnsupportedOperationException(); }
    public void indication(int arg0, int arg1, int arg2, int arg3, int arg4) { throw new UnsupportedOperationException(); }
    public void indicationByteSequence(int arg0, int arg1, int arg2, byte[] arg3) { throw new UnsupportedOperationException(); }
    public void indicationError(int arg0, int arg1, int arg2) { throw new UnsupportedOperationException(); }
    public void indicationVoid(int arg0, int arg1, int arg2) { throw new UnsupportedOperationException(); }
    public void asyncException(int arg0, java.lang.String arg1, int arg2) { throw new UnsupportedOperationException(); }
    public void registered(java.lang.String arg0, int arg1) { throw new UnsupportedOperationException(); }
    public void unregistered(java.lang.String arg0, int arg1) { throw new UnsupportedOperationException(); }
    public void processDatapoolChange(int arg0, int arg1, int arg2) { throw new UnsupportedOperationException(); }
    public void gotEvent(de.vw.mib.genericevents.EventGeneric arg0) throws java.lang.Exception { throw new UnsupportedOperationException(); }
    public de.vw.mib.bap.internal.timer.Timer createTimer(de.vw.mib.bap.internal.timer.TimerNotifier arg0, int arg1, int arg2, int arg3, long arg4) { throw new UnsupportedOperationException(); }
    public de.vw.mib.bap.internal.lcu.BAPLogicalControlUnit getLogicalControlUnit(int arg0) { throw new UnsupportedOperationException(); }
    public java.lang.String toString() { throw new UnsupportedOperationException(); }
}
