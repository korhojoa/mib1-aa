// SPDX-License-Identifier: GPL-3.0-only
package de.vw.mib.widgets.event;

public interface ViewChangedListener {
    public abstract void viewEntered(de.vw.mib.widgets.models.ViewModel arg0, de.vw.mib.widgets.models.ViewModel arg1);
    public abstract void viewLeft(de.vw.mib.widgets.models.ViewModel arg0, de.vw.mib.widgets.models.ViewModel arg1);
    public abstract void viewCovered();
    public abstract void viewUncovered();
    public abstract void viewSwitched();
}
