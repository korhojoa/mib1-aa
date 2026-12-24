// SPDX-License-Identifier: GPL-3.0-only
package de.vw.mib.genericevents;

public interface TaskInterface {
    public abstract void start() throws de.vw.mib.genericevents.GenericEventException;
    public abstract void stop();
    public abstract void dispatch(de.vw.mib.genericevents.EventGeneric arg0);
}
