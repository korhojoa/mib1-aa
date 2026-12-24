package org.korho.lsdextender.touch;

import de.vw.mib.datapool.ModelDatapool;
import de.vw.mib.datapool.ModelDatapoolObserver;
import de.vw.mib.event.Event;
import de.vw.mib.event.dispatcher.ViewEventDispatcher;
import de.vw.mib.graphics.Insets;
import de.vw.mib.graphics.image.Image;
import de.vw.mib.graphics.image.ScaleImage;
import de.vw.mib.timer.Timer;
import de.vw.mib.timer.TimerManager;
import de.vw.mib.viewmanager.ViewManager;
import de.vw.mib.widgets.controller.WidgetController;
import de.vw.mib.widgets.event.OutEventFiredListener;
import de.vw.mib.widgets.event.ViewChangedListener;
import de.vw.mib.widgets.models.ButtonModel;
import de.vw.mib.widgets.models.ContainerModel;
import de.vw.mib.widgets.models.TextAreaModel;
import de.vw.mib.widgets.models.ViewModel;
import de.vw.mib.widgets.models.WidgetModel;
import java.io.File;
import java.util.StringTokenizer;
import java.util.Vector;
import org.korho.lsdextender.Config;
import org.korho.lsdextender.EventClock;
import org.korho.lsdextender.LsdExtender;
import org.korho.lsdextender.NativeApps;
import org.korho.lsdextender.NativeAppSession;
import org.osgi.framework.BundleContext;
import org.osgi.framework.ServiceEvent;
import org.osgi.framework.ServiceListener;
import org.osgi.framework.ServiceReference;

/** Explicit MHIG MirrorLink entry integration; preserves all native controllers. */
public final class AndroidAutoEntry implements NativeApps.Host, Runnable,
        ModelDatapoolObserver, ViewChangedListener, OutEventFiredListener, ServiceListener {
    private static final int ENABLED = 24261;
    private static final int CONTEXT = 31146;
    private static AndroidAutoEntry active;
    private final Vector bindings = new Vector();
    private final Image icon;
    private Timer readiness;
    private ModelDatapool pool;
    private ViewEventDispatcher dispatcher;
    private TimerManager timers;
    private BundleContext context;
    private final Vector services = new Vector();
    private boolean serviceObserver;
    private boolean waitingLogged;
    private ViewModel watched;
    private boolean originalEnabled;
    private boolean ownsEnabled;
    private boolean queued;
    private volatile boolean closed;
    private boolean contextObserver;
    private boolean enabledObserver;
    private boolean hostInstalled;
    private boolean covered;
    private int attempts;

    private AndroidAutoEntry(Image icon) { this.icon = icon; }

    /** Feature-only startup. No core starter or stock handler is replaced. */
    public static synchronized void start() {
        if (active != null || !Config.getBool("lsdextender.androidauto.entry.enabled", false)) { return; }
        AndroidAutoEntry entry = null;
        try {
            String path = Config.get("lsdextender.androidauto.entry.icon", "");
            File file = new File(path);
            if (!file.isAbsolute() || !file.isFile()) { throw new IllegalStateException("Android Auto logo file is missing"); }
            // The native image SPI uses this same resource-root property.
            // Joining its skin path does not require initializing that JNI SPI.
            String prefix = new File(System.getProperty("spi.resourcepath", "/eso/hmi/lsd/Resources"), "skin").getPath();
            Image logo = new Image(new ScaleImage(imageName(prefix, file), new Insets(0, 0, 0, 0), ScaleImage.SCALEMODE_INTERPOLATE));
            entry = new AndroidAutoEntry(logo);
            active = entry;
            entry.begin(de.vw.mib.asl.framework.internal.framework.ServiceManager.bundleContext);
        } catch (Throwable failed) {
            if (entry != null) { entry.closeObservers(); }
            active = null;
            trace("unavailable: " + failed);
        }
    }

    private void begin(BundleContext value) throws org.osgi.framework.InvalidSyntaxException {
        if (value == null) { throw new IllegalStateException("native service registry unavailable"); }
        context = value;
        serviceObserver = true;
        context.addServiceListener(this, "(|(objectClass=de.vw.mib.datapool.ModelDatapool)"
            + "(objectClass=de.vw.mib.event.dispatcher.ViewEventDispatcher)"
            + "(objectClass=de.vw.mib.timer.TimerManager))");
        refreshServices();
    }

    private Object acquire(Class type) {
        ServiceReference reference = context.getServiceReference(type.getName());
        if (reference == null) { return null; }
        Object value = context.getService(reference);
        if (value != null) { services.addElement(reference); }
        return value;
    }

    private synchronized void refreshServices() {
        if (closed || hostInstalled) { return; }
        try {
            if (pool == null) { pool = (ModelDatapool)acquire(ModelDatapool.class); }
            if (dispatcher == null) { dispatcher = (ViewEventDispatcher)acquire(ViewEventDispatcher.class); }
            if (timers == null) { timers = (TimerManager)acquire(TimerManager.class); }
            if (pool == null || dispatcher == null || timers == null) {
                if (!waitingLogged) { trace("waiting for native entry services"); waitingLogged = true; }
                return;
            }
            install();
            trace("ready for the local receiver registration");
        } catch (Throwable failed) { closeObservers(); trace("native service registration failed: " + failed); }
    }

    public void serviceChanged(ServiceEvent event) {
        if (event.getType() == ServiceEvent.REGISTERED) { refreshServices(); }
    }

    private synchronized void install() {
        try {
            contextObserver = true;
            pool.registerObserver(CONTEXT, this);
            enabledObserver = true;
            pool.registerObserver(ENABLED, this);
            NativeApps.setHost(this);
            hostInstalled = true;
        } catch (Throwable failed) {
            closeObservers();
            throw new IllegalStateException("entry observer registration failed: " + failed);
        }
    }

    private synchronized void closeObservers() {
        closed = true;
        if (hostInstalled) { NativeApps.setHost(null); hostInstalled = false; }
        if (contextObserver) {
            contextObserver = false;
            try { pool.unregisterObserver(CONTEXT, this); }
            catch (Throwable failed) { trace("context observer cleanup failed: " + failed); }
        }
        if (enabledObserver) {
            enabledObserver = false;
            try { pool.unregisterObserver(ENABLED, this); }
            catch (Throwable failed) { trace("enabled observer cleanup failed: " + failed); }
        }
        if (serviceObserver) {
            serviceObserver = false;
            try { context.removeServiceListener(this); }
            catch (Throwable failed) { trace("service observer cleanup failed: " + failed); }
        }
        for (int i = 0; i < services.size(); i++) {
            try { context.ungetService((ServiceReference)services.elementAt(i)); }
            catch (Throwable failed) { trace("native service release failed: " + failed); }
        }
        services.removeAllElements();
    }

    /** A relative image identifier for the native SPI's existing skin file loader. */
    static String imageName(String prefix, File file) throws java.io.IOException {
        String base = new File(prefix + "0/Images").getCanonicalPath();
        StringTokenizer levels = new StringTokenizer(base, "/");
        StringBuffer result = new StringBuffer();
        while (levels.hasMoreTokens()) { levels.nextToken(); result.append("../"); }
        result.append(file.getCanonicalPath().substring(1));
        return result.toString();
    }

    public void connected(NativeAppSession session) {
        if (closed || !"android-auto".equals(session.name) || session.width != 800 || session.height != 480) {
            throw new IllegalStateException("only the live Android Auto receiver is supported");
        }
        schedule();
    }
    public void disconnected(NativeAppSession session) { if ("android-auto".equals(session.name)) { schedule(); } }
    public void datapoolValueChanged(int id) { schedule(); }

    private synchronized void schedule() {
        if (closed || queued) { return; }
        queued = true;
        try { dispatcher.invoke(this); }
        catch (Throwable failed) { queued = false; trace("native queue unavailable: " + failed); }
    }

    private boolean live() {
        NativeAppSession session = NativeApps.find("android-auto");
        return session != null && session.isConnected();
    }

    public void run() {
        synchronized (this) { queued = false; }
        if (closed) { return; }
        try {
            if (!live()) { retireView(); restoreEnabled(); stopTimer(); return; }
            ViewManager manager = de.vw.mib.viewmanager.internal.ServiceManager.viewManager;
            ViewModel view = manager == null || manager.getCurrentViewHandler() == null
                ? null : manager.getCurrentViewHandler().getRoot();
            if (view == null) { retryReadiness(); return; }
            if (watched != view) {
                stopTimer(); attempts = 0;
                retireView(); watched = view; covered = false;
                watched.addViewChangedListener(this);
            }
            if (!ownsEnabled) {
                originalEnabled = pool.getBoolean(ENABLED);
                ownsEnabled = true;
                if (!originalEnabled) { pool.setBoolean(ENABLED, true); }
                trace("available: receiver connected");
            }
            discover(view);
        } catch (Throwable failed) { trace("entry discovery failed: " + failed); retireView(); restoreEnabled(); stopTimer(); }
    }

    // Enabling the native list item queues its creation. A root can exist
    // before its enabled item or clone is attached to that root.
    private void discover(ViewModel view) {
        clearBindings();
        scan(view, 0);
        if (bindings.size() == 0) { retryReadiness(); }
        else { stopTimer(); attempts = 0; }
    }

    private void retryReadiness() {
        if (++attempts > 300) { trace("unavailable: native entry widgets missing after bounded startup wait"); stopTimer(); return; }
        if (readiness == null) {
            readiness = timers.createTimer(197088033, 200, true, this, dispatcher);
            readiness.setName("Android Auto entry readiness"); readiness.start();
        }
    }
    private void stopTimer() { if (readiness != null) { readiness.stop(); readiness = null; } }

    private void scan(WidgetModel node, int depth) {
        if (node == null || depth > 32) { return; }
        if ("ListItemMirrorLink".equals(node.get_name())) {
            WidgetModel label = find(node, "SettingName", 0);
            WidgetModel button = find(node, "ButtonMirrorlink", 0);
            if (label instanceof TextAreaModel && button instanceof ButtonModel && node.getController() != null) {
                Binding binding = new Binding(node.getController(), (TextAreaModel)label, (ButtonModel)button, icon);
                bindings.addElement(binding); binding.controller.addOutEventFiredListener(this);
            }
            return;
        }
        if (node instanceof ContainerModel) {
            WidgetModel[] children = ((ContainerModel)node).getChildren();
            for (int i = 0; children != null && i < children.length; i++) { scan(children[i], depth + 1); }
        }
    }
    private static WidgetModel find(WidgetModel node, String name, int depth) {
        if (node == null || depth > 16) { return null; }
        if (name.equals(node.get_name())) { return node; }
        if (node instanceof ContainerModel) {
            WidgetModel[] children = ((ContainerModel)node).getChildren();
            for (int i = 0; children != null && i < children.length; i++) {
                WidgetModel result = find(children[i], name, depth + 1);
                if (result != null) { return result; }
            }
        }
        return null;
    }

    public void outEventFired(WidgetController controller, String name, Event event) {
        if (closed || covered || watched == null || !watched.is_activated() || !live() || !"buttonReleased".equals(name)) { return; }
        for (int i = 0; i < bindings.size(); i++) {
            if (((Binding)bindings.elementAt(i)).controller == controller) {
                LsdExtender.feed(" menu: item=mirrorlink event=3437 t=" + EventClock.millis());
                return;
            }
        }
    }
    public void viewEntered(ViewModel previous, ViewModel next) { schedule(); }
    public void viewLeft(ViewModel previous, ViewModel next) { schedule(); }
    public void viewCovered() { covered = true; }
    public void viewUncovered() { covered = false; schedule(); }
    public void viewSwitched() { schedule(); }

    private void clearBindings() {
        for (int i = 0; i < bindings.size(); i++) {
            Binding binding = (Binding)bindings.elementAt(i);
            binding.controller.removeOutEventFiredListener(this); binding.restore();
        }
        bindings.removeAllElements();
    }
    private void retireView() {
        clearBindings();
        if (watched != null) { watched.removeViewChangedListener(this); watched = null; }
    }
    private void restoreEnabled() {
        if (ownsEnabled) {
            if (!originalEnabled && pool.getBoolean(ENABLED)) { pool.setBoolean(ENABLED, false); }
            ownsEnabled = false; trace("unavailable: receiver disconnected or entry retired");
        }
    }
    public static synchronized void stop() {
        final AndroidAutoEntry entry = active; active = null;
        if (entry == null) { return; }
        entry.closeObservers();
        Runnable cleanup = new Runnable() {
            public void run() { entry.stopTimer(); entry.retireView(); entry.restoreEnabled(); }
        };
        if (entry.dispatcher == null) { cleanup.run(); }
        else { entry.dispatcher.invoke(cleanup); }
    }
    private static void trace(String text) { LsdExtender.trace(" Android Auto entry: " + EventClock.stamp() + " " + text); }

    static final class Binding {
        final WidgetController controller;
        private final TextAreaModel label;
        private final ButtonModel button;
        private final String text;
        private final Image[] stateImages;
        private final Image[] owned;
        Binding(WidgetController controller, TextAreaModel label, ButtonModel button, Image icon) {
            this.controller = controller; this.label = label; this.button = button;
            text = label.get_text(); stateImages = button.get_imagesState();
            owned = new Image[stateImages == null || stateImages.length == 0 ? 8 : stateImages.length];
            for (int i = 0; i < owned.length; i++) { owned[i] = icon; }
            try { label.set_text("Android Auto"); button.set_imagesState(owned); }
            catch (Throwable failed) {
                restore();
                throw new IllegalStateException("entry branding failed: " + failed);
            }
        }
        void restore() {
            if ("Android Auto".equals(label.get_text())) { label.set_text(text); }
            if (button.get_imagesState() == owned) { button.set_imagesState(stateImages); }
        }
    }
}
