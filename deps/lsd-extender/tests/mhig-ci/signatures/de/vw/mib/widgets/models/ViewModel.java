// SPDX-License-Identifier: GPL-3.0-only
package de.vw.mib.widgets.models;

public interface ViewModel extends de.vw.mib.widgets.models.TransformContainerModel {
    public abstract void addViewChangedListener(de.vw.mib.widgets.event.ViewChangedListener arg0);
    public abstract void removeViewChangedListener(de.vw.mib.widgets.event.ViewChangedListener arg0);
    public abstract void init();
}
