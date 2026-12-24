package org.korho.lsdextender.touch;

import de.vw.mib.datapool.ModelDatapool;
import de.vw.mib.event.dispatcher.ViewEventDispatcher;
import de.vw.mib.graphics.image.Image;
import de.vw.mib.widgets.controller.WidgetController;
import de.vw.mib.widgets.event.OutEventFiredListener;
import de.vw.mib.widgets.models.ButtonModel;
import de.vw.mib.widgets.models.ContainerModel;
import de.vw.mib.widgets.models.TextAreaModel;
import de.vw.mib.widgets.models.ViewModel;
import de.vw.mib.widgets.models.WidgetModel;
import java.io.File;
import java.lang.reflect.Constructor;
import java.lang.reflect.Field;
import java.lang.reflect.InvocationHandler;
import java.lang.reflect.InvocationTargetException;
import java.lang.reflect.Method;
import java.lang.reflect.Proxy;
import java.util.ArrayList;
import java.util.List;
import org.korho.lsdextender.NativeAppSession;
import org.korho.lsdextender.NativeApps;

/** Host lifecycle controls against the original MHIG API interfaces. No rendering claim. */
public final class AndroidAutoEntryTest {
    private static int checks;
    private static void check(boolean value, String text) {
        if (!value) { throw new AssertionError(text); }
        checks++; System.out.println("PASS " + text);
    }
    private static Object proxy(Class<?> type, InvocationHandler handler) {
        return Proxy.newProxyInstance(type.getClassLoader(), new Class<?>[]{type}, handler);
    }
    private static Object defaultValue(Method method) {
        Class<?> type = method.getReturnType();
        if (type == Boolean.TYPE) { return false; }
        if (type == Integer.TYPE) { return 0; }
        if (type == Long.TYPE) { return 0L; }
        if (type == Float.TYPE) { return 0F; }
        return null;
    }
    private static void field(Object target, String name, Object value) throws Exception {
        Field field = AndroidAutoEntry.class.getDeclaredField(name);
        field.setAccessible(true); field.set(target, value);
    }
    private static Object call(Object target, String name, Class<?>[] types, Object... args) throws Exception {
        Method method = AndroidAutoEntry.class.getDeclaredMethod(name, types);
        method.setAccessible(true); return method.invoke(target, args);
    }
    private static AndroidAutoEntry entry() throws Exception {
        Constructor<AndroidAutoEntry> constructor = AndroidAutoEntry.class.getDeclaredConstructor(Image.class);
        constructor.setAccessible(true);
        AndroidAutoEntry entry = constructor.newInstance(new Image());
        field(entry, "dispatcher", de.vw.mib.widgets.internal.ServiceManager.eventDispatcher);
        return entry;
    }
    private static final class Widget implements InvocationHandler {
        String name, text = "MirrorLink";
        Image[] images = new Image[]{new Image()};
        WidgetModel[] children;
        WidgetController controller;
        boolean failImages;
        Widget(String name) { this.name = name; }
        public Object invoke(Object own, Method method, Object[] args) {
            String operation = method.getName();
            if (operation.equals("get_name")) { return name; }
            if (operation.equals("getChildren")) { return children; }
            if (operation.equals("getController")) { return controller; }
            if (operation.equals("get_text")) { return text; }
            if (operation.equals("set_text")) { text = (String)args[0]; }
            if (operation.equals("get_imagesState")) { return images; }
            if (operation.equals("set_imagesState")) {
                if (failImages) { throw new IllegalStateException("image assignment refused"); }
                images = (Image[])args[0];
            }
            if (operation.equals("is_activated")) { return true; }
            return defaultValue(method);
        }
    }
    private static final class Controller implements InvocationHandler {
        final List<OutEventFiredListener> listeners = new ArrayList<OutEventFiredListener>();
        int stock;
        final WidgetController value = (WidgetController)proxy(WidgetController.class, this);
        Controller() {
            listeners.add(new OutEventFiredListener() {
                public void outEventFired(WidgetController controller, String name, de.vw.mib.event.Event event) { stock++; }
            });
        }
        public Object invoke(Object own, Method method, Object[] args) {
            if (method.getName().equals("addOutEventFiredListener")) { listeners.add((OutEventFiredListener)args[0]); }
            if (method.getName().equals("removeOutEventFiredListener")) { listeners.remove(args[0]); }
            return defaultValue(method);
        }
        void release() {
            for (OutEventFiredListener listener : new ArrayList<OutEventFiredListener>(listeners)) {
                listener.outEventFired(value, "buttonReleased", null);
            }
        }
    }
    private static final class Pool implements InvocationHandler {
        final List<Integer> observers = new ArrayList<Integer>();
        boolean fail;
        public Object invoke(Object own, Method method, Object[] args) {
            if (method.getName().equals("registerObserver")) {
                observers.add((Integer)args[0]);
                if (fail && ((Integer)args[0]).intValue() == 24261) { throw new IllegalStateException("partial subscription"); }
            }
            if (method.getName().equals("unregisterObserver")) { observers.remove(args[0]); }
            return defaultValue(method);
        }
    }
    private static void serve() throws Exception {
        final List<Runnable> queued = new ArrayList<Runnable>();
        de.vw.mib.widgets.internal.ServiceManager.eventDispatcher = (ViewEventDispatcher)proxy(
            ViewEventDispatcher.class, new InvocationHandler() {
                public Object invoke(Object own, Method method, Object[] values) {
                    if (method.getName().equals("invoke")) { synchronized (queued) { queued.add((Runnable)values[0]); } }
                    return defaultValue(method);
                }
            });
        AndroidAutoEntry entry = entry();
        field(entry, "pool", proxy(ModelDatapool.class, new Pool()));
        call(entry, "install", new Class<?>[0]);
        java.net.ServerSocket server = new java.net.ServerSocket(0, 2, java.net.InetAddress.getByName("127.0.0.1"));
        server.setSoTimeout(10000);
        Field publisherServer = org.korho.lsdextender.Publisher.class.getDeclaredField("server");
        publisherServer.setAccessible(true); publisherServer.set(null, server);
        System.out.println("PORT " + server.getLocalPort()); System.out.flush();
        Method add = org.korho.lsdextender.Publisher.class.getDeclaredMethod("addClient", java.net.Socket.class);
        add.setAccessible(true);
        try {
            // Actual Publisher client dispatch on two private loopback sockets.
            add.invoke(null, server.accept()); add.invoke(null, server.accept());
            long end = System.currentTimeMillis() + 5000;
            while (NativeApps.find("android-auto") == null && System.currentTimeMillis() < end) { Thread.sleep(10); }
            check(NativeApps.find("android-auto") != null, "actual Publisher accepted the receiver registration");
            Controller controller = new Controller();
            Widget label = new Widget("SettingName"), button = new Widget("ButtonMirrorlink"), item = new Widget("ListItemMirrorLink");
            item.controller = controller.value;
            item.children = new WidgetModel[]{(TextAreaModel)proxy(TextAreaModel.class, label), (ButtonModel)proxy(ButtonModel.class, button)};
            field(entry, "watched", proxy(ViewModel.class, new Widget("main menu")));
            call(entry, "scan", new Class<?>[]{WidgetModel.class, Integer.TYPE}, proxy(ContainerModel.class, item), 0);
            controller.release();
            check(controller.stock == 1, "real protocol release preserves the original callback");
            while (NativeApps.find("android-auto") != null && System.currentTimeMillis() < end) { Thread.sleep(10); }
            check(NativeApps.find("android-auto") == null, "actual Publisher retires the disconnected receiver");
            entry.run();
            check(controller.listeners.size() == 1 && label.text.equals("MirrorLink"), "disconnection restores the entry through its production lifecycle");
            call(entry, "closeObservers", new Class<?>[0]);
        } finally { server.close(); }
    }

    public static void main(String[] args) throws Exception {
        if (args.length == 1 && args[0].equals("serve")) {
            serve(); System.out.println("PASS real Publisher and receiver integration"); return;
        }
        final List<Runnable> queued = new ArrayList<Runnable>();
        de.vw.mib.widgets.internal.ServiceManager.eventDispatcher = (ViewEventDispatcher)proxy(
            ViewEventDispatcher.class, new InvocationHandler() {
                public Object invoke(Object own, Method method, Object[] values) {
                    if (method.getName().equals("invoke")) { queued.add((Runnable)values[0]); }
                    return defaultValue(method);
                }
            });
        Widget label = new Widget("SettingName"), button = new Widget("ButtonMirrorlink");
        TextAreaModel text = (TextAreaModel)proxy(TextAreaModel.class, label);
        ButtonModel icon = (ButtonModel)proxy(ButtonModel.class, button);
        Controller controller = new Controller();
        Image[] original = button.images;
        AndroidAutoEntry.Binding binding = new AndroidAutoEntry.Binding(controller.value, text, icon, new Image());
        check(label.text.equals("Android Auto") && button.images != original, "owned caption and logo array applied");
        check(original.length == 1 && original[0] != button.images[0], "original image array is never mutated");
        binding.restore();
        check(label.text.equals("MirrorLink") && button.images == original, "original caption and logo reference restored");
        binding = new AndroidAutoEntry.Binding(controller.value, text, icon, new Image());
        label.text = "external caption"; Image[] external = new Image[]{new Image()}; button.images = external;
        binding.restore();
        check(label.text.equals("external caption") && button.images == external, "cleanup preserves later external changes");
        label.text = "MirrorLink"; button.images = original; button.failImages = true;
        try { new AndroidAutoEntry.Binding(controller.value, text, icon, new Image()); throw new AssertionError("assignment accepted"); }
        catch (IllegalStateException expected) { check(label.text.equals("MirrorLink"), "failed logo assignment restores caption"); }
        button.failImages = false;
        AndroidAutoEntry entry = entry();
        Widget item = new Widget("ListItemMirrorLink"); item.controller = controller.value;
        item.children = new WidgetModel[]{text, icon};
        ContainerModel root = (ContainerModel)proxy(ContainerModel.class, item);
        call(entry, "scan", new Class<?>[]{WidgetModel.class, Integer.TYPE}, root, 0);
        check(controller.listeners.size() == 2, "entry adds its own listener beside the original listener");
        controller.release();
        check(controller.stock == 1, "original release callback remains delivered");
        call(entry, "retireView", new Class<?>[0]);
        check(controller.listeners.size() == 1 && label.text.equals("MirrorLink") && button.images == original,
            "retirement removes only its listener and restores branding");
        controller.release(); check(controller.stock == 2, "retirement preserves original event delivery");
        final int[] timerStarts = new int[1];
        final int[] timerStops = new int[1];
        de.vw.mib.timer.Timer timer = (de.vw.mib.timer.Timer)proxy(de.vw.mib.timer.Timer.class, new InvocationHandler() {
            public Object invoke(Object own, Method method, Object[] values) {
                if (method.getName().equals("start")) { timerStarts[0]++; }
                if (method.getName().equals("stop")) { timerStops[0]++; }
                return defaultValue(method);
            }
        });
        final de.vw.mib.timer.Timer callbackTimer = timer;
        field(entry, "timers", proxy(de.vw.mib.timer.TimerManager.class, new InvocationHandler() {
            public Object invoke(Object own, Method method, Object[] values) {
                if (method.getName().equals("createTimer")) { return callbackTimer; }
                return defaultValue(method);
            }
        }));
        Widget lateRoot = new Widget("MenuDesktopFlowlist");
        lateRoot.children = new WidgetModel[0];
        ViewModel lateView = (ViewModel)proxy(ViewModel.class, lateRoot);
        call(entry, "discover", new Class<?>[]{ViewModel.class}, lateView);
        check(timerStarts[0] == 1 && controller.listeners.size() == 1,
            "an existing root without the asynchronously enabled item keeps bounded discovery active");
        lateRoot.children = new WidgetModel[]{root};
        call(entry, "discover", new Class<?>[]{ViewModel.class}, lateView);
        check(timerStops[0] == 1 && controller.listeners.size() == 2 && label.text.equals("Android Auto"),
            "late native item attaches branding and the listener before discovery stops");
        call(entry, "retireView", new Class<?>[0]);
        Pool pool = new Pool(); pool.fail = true;
        field(entry, "pool", proxy(ModelDatapool.class, pool));
        try { call(entry, "install", new Class<?>[0]); throw new AssertionError("partial install accepted"); }
        catch (InvocationTargetException expected) {
            check(expected.getCause() instanceof IllegalStateException && pool.observers.isEmpty(),
                "partial observer registration removes every added observer");
        }
        entry.datapoolValueChanged(31146);
        check(queued.isEmpty(), "failed startup cannot queue stale work");
        entry = entry(); pool = new Pool(); field(entry, "pool", proxy(ModelDatapool.class, pool));
        call(entry, "install", new Class<?>[0]);
        check(pool.observers.size() == 2, "healthy startup observes context and availability");
        field(null, "active", entry);
        AndroidAutoEntry.stop();
        check(pool.observers.isEmpty() && queued.size() == 1, "stop immediately retires observers and queues native cleanup");
        int count = queued.size(); entry.datapoolValueChanged(31146);
        check(queued.size() == count, "late callback cannot requeue after stop");
        for (Runnable work : queued) { work.run(); }
        Method register = NativeApps.class.getDeclaredMethod("register", String.class, NativeAppSession.Output.class);
        register.setAccessible(true);
        try {
            register.invoke(null, "1 android-auto 64 800 480", new NativeAppSession.Output() { public void send(String line) { } });
            throw new AssertionError("retired host accepted a session");
        } catch (InvocationTargetException expected) {
            check(expected.getCause() instanceof IllegalStateException, "retired host rejects new receiver registration");
        }
        check(AndroidAutoEntry.imageName("/eso/hmi/lsd/Resources/skin", new File("/fs/sdb0/android-auto.png"))
            .equals("../../../../../../fs/sdb0/android-auto.png"), "logo identifier resolves through the native skin prefix");
        System.out.println("PASS " + checks + " MHIG Android Auto entry controls (host models)");
    }
}
