// SPDX-License-Identifier: GPL-3.0-only
package de.vw.mib.viewmanager.internal;

public interface ViewHandler {
    public abstract java.lang.String getName();
    public abstract de.vw.mib.widgets.View getRoot();
    public abstract void create();
    public abstract void init(boolean arg0);
}
