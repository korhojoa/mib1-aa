// SPDX-License-Identifier: GPL-3.0-only
package de.vw.mib.widgets.internal;

public final class ServiceManager {
    public static de.vw.mib.event.dispatcher.ViewEventDispatcher eventDispatcher;
    public static de.vw.mib.timer.TimerManager timerManager;
    public static org.osgi.framework.BundleContext bundleContext;
}
