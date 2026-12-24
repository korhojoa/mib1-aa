// SPDX-License-Identifier: GPL-3.0-only
package de.vw.mib.genericevents;

public interface EventFactory {
    public abstract de.vw.mib.genericevents.EventGeneric newEvent();
    public abstract de.vw.mib.genericevents.EventGeneric newEvent(java.io.DataInputStream arg0) throws java.io.IOException;
    public abstract de.vw.mib.genericevents.EventGeneric newEvent(de.vw.mib.genericevents.EventGeneric arg0);
    public abstract de.vw.mib.genericevents.EventGeneric newEvent(int arg0);
    public abstract de.vw.mib.genericevents.EventGeneric newEvent(int arg0, int arg1, int arg2);
    public abstract de.vw.mib.genericevents.EventGeneric newEvent(int arg0, int arg1, int arg2, int arg3);
}
