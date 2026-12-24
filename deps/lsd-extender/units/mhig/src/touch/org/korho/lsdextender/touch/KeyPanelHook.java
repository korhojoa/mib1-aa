package org.korho.lsdextender.touch;

import de.vw.mib.asl.framework.internal.framework.ServiceManager;
import de.vw.mib.asl.framework.internal.framework.dsi.DSIServiceLocator;
import de.vw.mib.asl.framework.internal.framework.dsi.DSIServiceStateListener;
import de.vw.mib.genericevents.Target;
import org.dsi.ifc.keypanel.DSIKeyPanel;
import org.dsi.ifc.keypanel.DSIKeyPanelListener;
import org.korho.lsdextender.LsdExtender;
import org.korho.lsdextender.OwnedMhigTarget;

/** Adds only our typed response/state listeners and notification subscription. */
public final class KeyPanelHook implements Runnable {
    interface Queue { void post(Runnable work); }
    interface Backend {
        void addState(DSIServiceStateListener state);
        void removeState(DSIServiceStateListener state);
        void bind(DSIKeyPanelListener listener);
        void unbind(DSIKeyPanelListener listener);
    }
    private static Registration registration;

    public void run() {
        if (registration != null) { return; }
        Target target = OwnedMhigTarget.target();
        DSIServiceLocator locator = ServiceManager.dsiServiceLocator;
        if (target == null || locator == null) { throw new IllegalStateException("owned key-panel framework unavailable"); }
        KeyPanelFeed.init();
        registration = new Registration(new NativeBackend(locator, target), new Queue() {
            public void post(Runnable work) { OwnedMhigTarget.post(work); }
        });
        registration.start();
        AndroidAutoEntry.start();
        OwnedMhigTarget.onShutdown(new Runnable() { public void run() { shutdown(); } });
    }

    /** Run on the owned ASL task before retiring its target. */
    public static void shutdown() {
        Registration current = registration;
        registration = null;
        if (current != null) { current.shutdown(); }
        AndroidAutoEntry.stop();
    }

    private static final class NativeBackend implements Backend {
        private static final int[] ATTRIBUTES = {1, 2, 13};
        private final DSIServiceLocator locator;
        private final Target target;
        private DSIKeyPanel service;
        NativeBackend(DSIServiceLocator locator, Target target) { this.locator = locator; this.target = target; }
        public void addState(DSIServiceStateListener state) { locator.addServiceStateListener(DSIKeyPanel.class, state); }
        public void removeState(DSIServiceStateListener state) { locator.removeServiceStateListener(DSIKeyPanel.class, state); }
        public void bind(DSIKeyPanelListener listener) {
            service = (DSIKeyPanel) locator.getService(target, DSIKeyPanel.class);
            if (service == null) { throw new IllegalStateException("native key-panel service unavailable"); }
            locator.addResponseListener(target, DSIKeyPanelListener.class, listener);
            try { service.setNotification(ATTRIBUTES, listener); }
            catch (Throwable failed) {
                try { service.clearNotification(ATTRIBUTES, listener); }
                finally { locator.removeResponseListener(target, DSIKeyPanelListener.class, listener); service = null; }
                throw new IllegalStateException("owned key notifications failed: " + failed);
            }
        }
        public void unbind(DSIKeyPanelListener listener) {
            try { if (service != null) { service.clearNotification(ATTRIBUTES, listener); } }
            finally { locator.removeResponseListener(target, DSIKeyPanelListener.class, listener); service = null; }
        }
    }

    static final class Registration implements DSIServiceStateListener {
        private final Backend backend;
        private final Queue queue;
        private KeyPanelListener listener;
        private boolean closed;
        private int generation;
        Registration(Backend backend, Queue queue) { this.backend = backend; this.queue = queue; }
        void start() { backend.addState(this); }
        public void registered(String type, int instance) { if (instance == 0) { change(true); } }
        public void unregistered(String type, int instance) { if (instance == 0) { change(false); } }
        private synchronized void change(final boolean available) {
            if (closed) { return; }
            final int version = ++generation;
            if (!available && listener != null) { listener.close(); }
            try {
                queue.post(new Runnable() {
                    public void run() {
                        synchronized (Registration.this) {
                            if (closed || version != generation) { return; }
                            try {
                                clear();
                                if (available) {
                                    KeyPanelListener next = new KeyPanelListener();
                                    try { backend.bind(next); listener = next; }
                                    catch (RuntimeException failed) { next.close(); throw failed; }
                                    catch (LinkageError failed) { next.close(); throw failed; }
                                    LsdExtender.trace(" own key-panel listener subscribed");
                                }
                            } catch (Throwable failed) { LsdExtender.trace(" own key-panel subscription failed: " + failed); }
                        }
                    }
                });
            } catch (Throwable failed) { LsdExtender.trace(" own key-panel queue failed: " + failed); }
        }
        private void clear() {
            KeyPanelListener previous = listener; listener = null;
            if (previous != null) { previous.close(); backend.unbind(previous); }
        }
        synchronized void shutdown() {
            if (closed) { return; }
            closed = true; generation++;
            try { clear(); }
            finally { backend.removeState(this); }
        }
    }
}
