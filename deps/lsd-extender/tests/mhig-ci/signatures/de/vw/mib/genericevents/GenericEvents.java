// SPDX-License-Identifier: GPL-3.0-only
package de.vw.mib.genericevents;

public interface GenericEvents {
    public abstract de.vw.mib.genericevents.EventDispatcherHSM getEventDispatcher();
    public abstract de.vw.mib.genericevents.EventFactory getEventFactory();
}
