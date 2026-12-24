// SPDX-License-Identifier: GPL-3.0-only
package de.vw.mib.genericevents;

public interface EventSender {
    public abstract void send(de.vw.mib.genericevents.EventGeneric arg0) throws de.vw.mib.genericevents.GenericEventException;
}
