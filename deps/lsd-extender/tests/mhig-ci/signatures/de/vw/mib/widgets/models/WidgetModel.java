// SPDX-License-Identifier: GPL-3.0-only
package de.vw.mib.widgets.models;

public interface WidgetModel {
    public abstract java.lang.String get_name();
    public abstract boolean is_activated();
    public abstract void init(de.vw.mib.widgets.models.ViewModel arg0);
    public abstract de.vw.mib.widgets.controller.WidgetController getController();
    public abstract de.vw.mib.widgets.models.WidgetModel getParent();
}
