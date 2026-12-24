// SPDX-License-Identifier: GPL-3.0-only
package de.vw.mib.asl.framework.internal.framework;

public final class ServiceManager {
    public static final java.lang.String TASK_HSM = null;
    public static de.vw.mib.log4mib.Logger logger;
    public static de.vw.mib.timer.TimerManager timerManager;
    public static de.vw.mib.genericevents.GenericEvents eventMain;
    public static de.vw.mib.asl.framework.internal.framework.dsi.DSIServiceLocator dsiServiceLocator;
    public static de.vw.mib.event.dispatcher.SystemEventDispatcher eventDispatcher;
    public static org.osgi.framework.BundleContext bundleContext;
}
