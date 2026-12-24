package org.korho.lsdextender;

import de.vw.mib.asl.framework.internal.framework.ServiceManager;
import de.vw.mib.asl.framework.internal.framework.dsi.DSIServiceStateListener;
import de.vw.mib.genericevents.Target;
import java.lang.reflect.InvocationHandler;
import java.lang.reflect.Method;
import java.lang.reflect.Proxy;
import org.dsi.ifc.base.DSIBase;
import org.dsi.ifc.base.DSIListener;

/** MHIG vehicle measurements on the existing feed. No model or file writer.
 * Subscriptions run from service registration. Every notification carries
 * validity; no heartbeat renews a measurement. Scales remain unit-test items.
 */
public final class VehicleFeed implements InvocationHandler {
    private static final int FAHRENHEIT = 1;
    private static boolean started;
    private static VehicleFeed active;
    private final java.util.Vector registrations = new java.util.Vector();
    private volatile boolean closed;

    private VehicleFeed() { }

    /** Called by our own target initialization on the original ASL task. */
    public static synchronized void start(final Target target) {
        if (started || !Config.getBool("lsdextender.vehicle.enabled", false)) { return; }
        if (target == null || ServiceManager.dsiServiceLocator == null) {
            throw new IllegalStateException("owned vehicle framework unavailable");
        }
        started = true;
        active = new VehicleFeed();
        try {
            active.subscribe(target, "carhybrid.DSICarHybrid", new int[]{2,8});
            active.subscribe(target, "careco.DSICarEco", new int[]{32});
            active.subscribe(target, "carkombi.DSICarKombi", new int[]{36});
            OwnedMhigTarget.onShutdown(new Runnable() { public void run() { shutdown(target); } });
        } catch (Throwable failed) {
            shutdown(target);
            LsdExtender.trace(" vehicle: subscription failed t=" + EventClock.millis() + " error=" + failed);
        }
    }

    private static synchronized void shutdown(Target target) {
        if (active == null) { return; }
        VehicleFeed previous = active; active = null; previous.closed = true; started = false;
        for (int i = 0; i < previous.registrations.size(); i++) {
            Object[] entry = (Object[]) previous.registrations.elementAt(i);
            try {
                ServiceManager.dsiServiceLocator.removeServiceStateListener((Class) entry[0], (DSIServiceStateListener) entry[2]);
                DSIBase service = ServiceManager.dsiServiceLocator.getService(target, (Class) entry[0]);
                if (service != null) { service.clearNotification((int[]) entry[3], (DSIListener) entry[1]); }
            } catch (Throwable failed) { LsdExtender.trace(" vehicle: owned cleanup failed: " + failed); }
        }
    }

    private void subscribe(final Target target, String suffix, final int[] attrs) throws Exception {
        final Class serviceClass = Class.forName("org.dsi.ifc." + suffix);
        Class listenerClass = Class.forName("org.dsi.ifc." + suffix + "Listener");
        final DSIListener listener = (DSIListener) Proxy.newProxyInstance(
            listenerClass.getClassLoader(), new Class[]{listenerClass}, this);
        DSIServiceStateListener state = new DSIServiceStateListener() {
            public void registered(String name, int instance) {
                if (closed || instance != 0) { return; }
                try {
                    DSIBase service = ServiceManager.dsiServiceLocator.getService(target, serviceClass);
                    service.setNotification(attrs, listener);
                    LsdExtender.trace(" vehicle: subscribed t=" + EventClock.millis() + " service=" + name);
                } catch (Throwable t) {
                    LsdExtender.trace(" vehicle: subscribe failed t=" + EventClock.millis() + " error=" + t);
                }
            }
            public void unregistered(String name, int instance) {
                if (!closed && instance == 0) { emit("all", 0, false); }
            }
        };
        registrations.addElement(new Object[]{serviceClass, listener, state, attrs});
        ServiceManager.dsiServiceLocator.addServiceStateListener(serviceClass, state);
    }

    private static int integer(Object value, String field) throws Exception {
        return value.getClass().getField(field).getInt(value);
    }
    private static float decimal(Object value, String field) throws Exception {
        return value.getClass().getField(field).getFloat(value);
    }

    /** Public for the real-class JVM test; all notification entry points fail closed. */
    public Object invoke(Object proxy, Method method, Object[] args) {
        String name = method.getName();
        if (name.equals("hashCode")) { return new Integer(System.identityHashCode(proxy)); }
        if (name.equals("equals")) { return Boolean.valueOf(proxy == args[0]); } // NOPMD CompareObjectsWithEquals - proxy identity contract, not value equality.
        if (name.equals("toString")) { return "MHIG VehicleFeed listener"; }
        try {
            if (closed) { return null; }
            if (args == null || args.length < 2) { return null; }
            boolean valid = ((Integer) args[args.length - 1]).intValue() == 1;
            Object value = args[0];
            if (name.equals("updateHybridCharge")) {
                int soc = ((Integer) value).intValue();
                emit("soc_pct", soc, valid && soc >= 0 && soc <= 100);
            } else if (name.equals("updateBatteryControlChargeState")) {
                int soc = integer(value, "currentChargeLevel");
                emit("soc_pct", soc, valid && soc >= 0 && soc <= 100);
            } else if (name.equals("updateRDResidualEnergy1")) {
                float energy = decimal(value, "value");
                boolean ok = valid && integer(value, "state") == 1 && integer(value, "unit") == 1
                    && !Float.isNaN(energy) && !Float.isInfinite(energy) && energy >= 0 && energy < 1000000;
                emit("residual_energy_wh", ok ? Math.round(energy * 1000.0F) : 0, ok);
            } else if (name.equals("updateBCOutsideTemperature")) {
                float temperature = decimal(value, "temperatureValue");
                int unit = integer(value, "temperatureUnit");
                boolean ok = valid && integer(value, "state") == 1 && (unit == 0 || unit == 1)
                    && !Float.isNaN(temperature) && !Float.isInfinite(temperature);
                if (unit == FAHRENHEIT) { temperature = (temperature - 32.0F) * 5.0F / 9.0F; }
                LsdExtender.trace(" vehicle: field=temp_c value=" + temperature + " valid=" + (ok ? 1 : 0)
                    + " t=" + EventClock.millis());
            }
        } catch (Throwable t) {
            emit("all", 0, false);
            LsdExtender.trace(" vehicle: decode failed t=" + EventClock.millis() + " error=" + t);
        }
        return null;
    }

    private static void emit(String field, long value, boolean valid) {
        LsdExtender.trace(" vehicle: field=" + field + " value=" + value + " valid=" + (valid ? 1 : 0)
            + " t=" + EventClock.millis());
    }
}
