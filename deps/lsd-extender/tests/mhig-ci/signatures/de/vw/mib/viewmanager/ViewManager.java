// SPDX-License-Identifier: GPL-3.0-only
package de.vw.mib.viewmanager;

public interface ViewManager extends de.vw.mib.event.consumer.ViewManagerEventConsumer {
    public abstract de.vw.mib.viewmanager.internal.ViewHandler getCurrentViewHandler();
}
