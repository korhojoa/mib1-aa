// SPDX-License-Identifier: GPL-3.0-only
package de.vw.mib.widgets.models;

public interface ContainerModel extends de.vw.mib.widgets.models.WidgetModel,de.vw.mib.widgets.layout.Layoutable,de.vw.mib.widgets.animation.Animator,de.vw.mib.widgets.interfaces.SWYSAccessible {
    public abstract de.vw.mib.widgets.models.WidgetModel[] getChildren();
    public abstract void getChildren(java.util.List arg0, int arg1);
}
