// SPDX-License-Identifier: GPL-3.0-only
package de.vw.mib.widgets;

public abstract class AbstractWidget implements de.vw.mib.widgets.models.WidgetModel,de.vw.mib.pool.PooledObject {
    protected AbstractWidget() {}
    public void init(boolean arg0, int arg1, boolean arg2, de.vw.mib.animation.easing.EasingParams[] arg3, boolean arg4, int arg5, java.lang.String arg6, int arg7, de.vw.mib.graphics.Insets arg8, boolean arg9, int arg10, int arg11, int arg12) { throw new UnsupportedOperationException(); }
    public void init(de.vw.mib.widgets.models.ViewModel arg0) { throw new UnsupportedOperationException(); }
    public final java.lang.String toString() { throw new UnsupportedOperationException(); }
    public final java.lang.String get_name() { throw new UnsupportedOperationException(); }
    public final boolean is_activated() { throw new UnsupportedOperationException(); }
    public final de.vw.mib.widgets.controller.WidgetController getController() { throw new UnsupportedOperationException(); }
    public final de.vw.mib.widgets.models.WidgetModel getParent() { throw new UnsupportedOperationException(); }
}
