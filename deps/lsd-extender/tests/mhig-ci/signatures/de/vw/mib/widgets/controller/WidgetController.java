// SPDX-License-Identifier: GPL-3.0-only
package de.vw.mib.widgets.controller;

public interface WidgetController extends de.vw.mib.widgets.controller.interfaces.SWYSSpeakable {
    public abstract void init();
    public abstract void addOutEventFiredListener(de.vw.mib.widgets.event.OutEventFiredListener arg0);
    public abstract void removeOutEventFiredListener(de.vw.mib.widgets.event.OutEventFiredListener arg0);
}
