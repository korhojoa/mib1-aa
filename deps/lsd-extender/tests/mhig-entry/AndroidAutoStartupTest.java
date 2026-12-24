package org.korho.lsdextender.touch;

import de.vw.mib.datapool.ModelDatapool;
import de.vw.mib.event.dispatcher.ViewEventDispatcher;
import de.vw.mib.timer.TimerManager;
import java.lang.reflect.Field;
import java.lang.reflect.InvocationHandler;
import java.lang.reflect.Method;
import java.lang.reflect.Proxy;
import java.util.ArrayList;
import java.util.HashMap;
import java.util.IdentityHashMap;
import java.util.List;
import java.util.Map;
import org.korho.lsdextender.Config;
import org.korho.lsdextender.NativeApps;
import org.osgi.framework.BundleContext;
import org.osgi.framework.ServiceEvent;
import org.osgi.framework.ServiceListener;
import org.osgi.framework.ServiceReference;

/** Actual public startup with the same unavailable widget globals as the native refusal. */
public final class AndroidAutoStartupTest {
    private static int checks;
    private static void check(boolean value, String message) {
        if (!value) { throw new AssertionError(message); }
        checks++; System.out.println("PASS " + message);
    }
    private static Object proxy(Class<?> type, InvocationHandler handler) {
        return Proxy.newProxyInstance(type.getClassLoader(), new Class<?>[]{type}, handler);
    }
    private static Object host() throws Exception {
        Field field = NativeApps.class.getDeclaredField("host"); field.setAccessible(true);
        return field.get(null);
    }
    private static final class Registry implements InvocationHandler {
        final Map<String,Object> values = new HashMap<String,Object>();
        final Map<ServiceReference,String> types = new IdentityHashMap<ServiceReference,String>();
        final List<ServiceListener> listeners = new ArrayList<ServiceListener>();
        final List<Runnable> work = new ArrayList<Runnable>();
        final List<Integer> observers = new ArrayList<Integer>();
        final BundleContext context = (BundleContext)proxy(BundleContext.class, this);
        int acquired, released;
        public Object invoke(Object own, Method method, Object[] args) {
            String name = method.getName();
            if (name.equals("addServiceListener")) { listeners.add((ServiceListener)args[0]); }
            if (name.equals("removeServiceListener")) { listeners.remove(args[0]); }
            if (name.equals("getServiceReference")) {
                final String type = (String)args[0];
                if (!values.containsKey(type)) { return null; }
                ServiceReference reference = (ServiceReference)proxy(ServiceReference.class, new InvocationHandler() {
                    public Object invoke(Object ref, Method operation, Object[] ignored) {
                        if (operation.getName().equals("getProperty")) { return new String[]{type}; }
                        return null;
                    }
                });
                types.put(reference, type); return reference;
            }
            if (name.equals("getService")) { acquired++; return values.get(types.get(args[0])); }
            if (name.equals("ungetService")) { released++; return true; }
            return null;
        }
        void publish(Class<?> type, Object value) {
            values.put(type.getName(), value);
            ServiceReference ref = (ServiceReference)invoke(context, referenceMethod(), new Object[]{type.getName()});
            for (ServiceListener listener : new ArrayList<ServiceListener>(listeners)) {
                listener.serviceChanged(new ServiceEvent(ServiceEvent.REGISTERED, ref));
            }
        }
        private Method referenceMethod() {
            try { return BundleContext.class.getMethod("getServiceReference", String.class); }
            catch (NoSuchMethodException failed) { throw new AssertionError(failed); }
        }
        Object pool() {
            return proxy(ModelDatapool.class, new InvocationHandler() {
                public Object invoke(Object own, Method method, Object[] args) {
                    if (method.getName().equals("registerObserver")) { observers.add((Integer)args[0]); }
                    if (method.getName().equals("unregisterObserver")) { observers.remove(args[0]); }
                    if (method.getReturnType() == Boolean.TYPE) { return false; }
                    return null;
                }
            });
        }
        Object dispatcher() {
            return proxy(ViewEventDispatcher.class, new InvocationHandler() {
                public Object invoke(Object own, Method method, Object[] args) {
                    if (method.getName().equals("invoke")) { work.add((Runnable)args[0]); }
                    return null;
                }
            });
        }
        Object timers() {
            return proxy(TimerManager.class, new InvocationHandler() {
                public Object invoke(Object own, Method method, Object[] args) { return null; }
            });
        }
    }
    public static void main(String[] args) throws Exception {
        Config.override("lsdextender.androidauto.entry.enabled", "true");
        Config.override("lsdextender.androidauto.entry.icon", args[0]);
        // The real run reached ASL before these widget-global fields existed.
        de.vw.mib.widgets.internal.ServiceManager.eventDispatcher = null;
        de.vw.mib.widgets.internal.ServiceManager.timerManager = null;
        de.vw.mib.view.internal.ServiceManager.modelDatapool = null;
        Registry registry = new Registry();
        de.vw.mib.asl.framework.internal.framework.ServiceManager.bundleContext = registry.context;
        AndroidAutoEntry.start();
        check(host() == null && registry.listeners.size() == 1, "early startup waits through its own service listener");
        ServiceListener old = registry.listeners.get(0);
        registry.publish(ModelDatapool.class, registry.pool());
        registry.publish(ViewEventDispatcher.class, registry.dispatcher());
        check(host() == null && registry.observers.isEmpty(), "partial native availability exposes no receiver entry");
        registry.publish(TimerManager.class, registry.timers());
        check(host() != null && registry.observers.size() == 2, "late native services complete the original startup");
        registry.publish(TimerManager.class, registry.timers());
        check(registry.acquired == 3 && registry.observers.size() == 2, "duplicate registration does not acquire or subscribe twice");
        ServiceReference stale = registry.types.keySet().iterator().next();
        AndroidAutoEntry.stop();
        check(host() == null && registry.listeners.isEmpty() && registry.observers.isEmpty() && registry.released == 3,
            "stop removes only owned service and model registrations and releases all three uses");
        check(registry.work.size() == 1, "native cleanup uses the acquired dispatcher while widget globals are absent");
        registry.work.remove(0).run();
        old.serviceChanged(new ServiceEvent(ServiceEvent.REGISTERED, stale));
        check(host() == null && registry.acquired == 3, "retired service callback cannot reopen the entry");
        registry = new Registry();
        de.vw.mib.asl.framework.internal.framework.ServiceManager.bundleContext = registry.context;
        AndroidAutoEntry.start();
        old = registry.listeners.get(0);
        AndroidAutoEntry.stop();
        old.serviceChanged(new ServiceEvent(ServiceEvent.REGISTERED, stale));
        check(host() == null && registry.listeners.isEmpty() && registry.work.isEmpty(), "stop during startup wait leaves no pending native work");
        System.out.println("PASS " + checks + " actual Android Auto startup-order controls (host services)");
    }
}
