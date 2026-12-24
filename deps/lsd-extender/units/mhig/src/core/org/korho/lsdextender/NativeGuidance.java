package org.korho.lsdextender;

import de.vw.mib.asl.framework.internal.framework.ServiceManager;
import de.vw.mib.asl.framework.internal.framework.dsi.DSIInterceptor;
import de.vw.mib.asl.framework.internal.framework.dsi.DSIProxyDebugInterceptor;
import de.vw.mib.asl.framework.internal.framework.dsi.DSIServiceLocator;
import de.vw.mib.asl.framework.internal.framework.dsi.DSIServiceStateListener;
import de.vw.mib.asl.framework.internal.framework.dsi.util.RuntimeGeneratedConstants;
import de.vw.mib.asl.framework.internal.framework.dsi.util.Utils;
import de.vw.mib.bap.datatypes.BAPEntity;
import de.vw.mib.bap.internal.datapool.AbstractBAPDataPool;
import de.vw.mib.bap.internal.dispatcher.BAPDispatcherTarget;
import de.vw.mib.bap.internal.lcu.AbstractBAPFunctionControlUnit;
import de.vw.mib.bap.internal.lcu.BAPLogicalControlUnit;
import de.vw.mib.bap.mqbab.generated.navsd.serializer.DistanceToNextManeuver_Status;
import de.vw.mib.bap.mqbab.generated.navsd.serializer.ManeuverDescriptor_Status;
import de.vw.mib.bap.mqbab.generated.navsd.serializer.RG_Status_Status;
import de.vw.mib.bap.mqbab.generated.navsd.serializer.TurnToInfo_Status;
import de.vw.mib.bap.stream.BitStreamTransformer;
import de.vw.mib.genericevents.Target;
import de.vw.mib.timer.Timer;
import java.util.StringTokenizer;
import org.dsi.ifc.bap.DSIBAP;
import org.dsi.ifc.bap.DSIBAPListener;

/** Independent publisher. It never replaces a factory, stage, context or native callback. */
public final class NativeGuidance extends DSIInterceptor implements Runnable, CommandHandler {
    interface Backend {
        void start(NativeGuidance owner);
        void stop(NativeGuidance owner);
        void post(Runnable work);
        long now();
        boolean ready();
        int nativeStatus();
        int targetId();
        int requestMethod();
        int byteMethod();
        void send(int function, BAPEntity entity);
        void restore();
        void decision(String text);
    }

    private static final long CLOCK_UNAVAILABLE = -1L;
    private static final int RG_STATUS = 17;
    private static final long EXPIRY_MS = 6000L;
    private static NativeGuidance installed;
    private final Backend backend;
    private final boolean enabled;
    private final ThreadLocal caller = new ThreadLocal();
    private Thread owner;
    private Snapshot snapshot;
    private long expires;
    private boolean queued;
    private boolean closed;
    private boolean failed;
    private boolean published;
    private String lastDecision = "";

    public NativeGuidance() { this(new NativeBackend(), Config.getBool("lsdextender.guidance.enabled", false)); }
    NativeGuidance(Backend backend, boolean enabled) { this.backend = backend; this.enabled = enabled; }

    /** Invoked only through the owned MHIG feature startup, with output off by default. */
    public void run() {
        synchronized (NativeGuidance.class) {
            if (installed != null) { return; }
            installed = this;
        }
        LsdExtender.registerCommands(this);
        if (!enabled) { decide("guidance disabled"); return; }
        try {
            backend.start(this);
            OwnedMhigTarget.onShutdown(new Runnable() { public void run() { shutdown(); } });
        } catch (Throwable failed) {
            closed = true;
            backend.stop(this);
            decide("guidance startup refused: " + failed);
        }
    }

    public synchronized String command(String line) {
        if (!line.startsWith("guidance ")) { return null; }
        if (!enabled || closed || failed || !backend.ready()) { return "err guidance unavailable"; }
        final Snapshot next;
        try { next = Snapshot.parse(line); }
        catch (Exception invalid) { return "err guidance invalid: " + invalid.getMessage(); }
        long now = backend.now();
        if (now <= CLOCK_UNAVAILABLE) { return "err guidance clock unavailable"; }
        Thread client = Thread.currentThread();
        if (owner != null && owner != client && owner.isAlive() && now < expires) { // NOPMD CompareObjectsWithEquals - exact reader identity owns this session.
            return "err guidance another live connection owns it";
        }
        if (owner == null && !next.active) { return "ok guidance idle"; }
        owner = client;
        snapshot = next;
        expires = now + EXPIRY_MS;
        try { enqueue(); }
        catch (Throwable dispatchFailed) { failed = true; snapshot = null; owner = null; decide("guidance dispatch unavailable"); return "err guidance dispatch unavailable"; }
        return "ok guidance queued";
    }

    private synchronized void enqueue() {
        if (closed || queued) { return; }
        queued = true;
        try { backend.post(new Runnable() { public void run() { refresh(); } }); }
        catch (RuntimeException failed) { queued = false; throw failed; }
    }

    /** Timer and DSI callbacks only queue work; all publication stays on the owned ASL task. */
    synchronized void tick() {
        if (closed) { return; }
        try { enqueue(); }
        catch (Throwable dispatchFailed) { failed = true; owner = null; snapshot = null; decide("guidance dispatch unavailable"); }
    }

    synchronized void serviceLost() {
        owner = null;
        snapshot = null;
        published = false;
        decide("guidance service unavailable; ownership retired");
    }

    private synchronized void refresh() {
        queued = false;
        try { refreshOwned(); }
        catch (Throwable failure) {
            failed = true;
            owner = null;
            snapshot = null;
            try {
                if (published && backend.ready() && backend.nativeStatus() == 0) { backend.restore(); }
                published = false;
            } catch (Throwable cleanupFailed) { decide("guidance restore refused: " + cleanupFailed); }
            decide("guidance output stopped: " + failure);
        }
    }

    private void refreshOwned() {
        if (closed) { return; }
        if (failed) {
            if (published && backend.ready() && backend.nativeStatus() == 0) { backend.restore(); }
            published = false;
            return;
        }
        long now = backend.now();
        boolean expired = owner == null || !owner.isAlive() || now < 0L || now >= expires;
        if (expired || snapshot == null || !snapshot.active) {
            owner = null;
            snapshot = null;
            if (published && backend.ready() && backend.nativeStatus() == 0) { backend.restore(); }
            published = false;
            decide("guidance released");
            return;
        }
        if (!backend.ready()) { serviceLost(); return; }
        int nativeState = backend.nativeStatus();
        if (nativeState != 0) {
            published = false;
            decide(nativeState == 1 ? "guidance yields to native route" : "guidance native ownership unknown");
            return;
        }
        published = true; // A partial send also needs fresh native output on failure.
        snapshot.publish(backend);
        decide("guidance owned output published");
    }

    /** Additive interceptors always continue the original request and leave every argument unchanged. */
    public boolean before(String type, int instance, int method, Object[] arguments) { return true; }

    void observedCaller(int target, int method) { caller.set(new int[]{target, method}); }

    public void after(String type, int instance, int method, Object[] arguments) {
        if (!DSIBAP.class.getName().equals(type) || instance != 0) { return; }
        int[] source = (int[]) caller.get();
        caller.set(null);
        if (source == null || source[1] != method || source[0] == backend.targetId()) { return; }
        if (method != backend.requestMethod() && method != backend.byteMethod()) { return; }
        if (arguments == null || arguments.length < 2 || !(arguments[0] instanceof Integer) || !(arguments[1] instanceof Integer)) { return; }
        int lcu = ((Integer) arguments[0]).intValue();
        int function = ((Integer) arguments[1]).intValue();
        if (lcu == 50 && (function == 17 || function == 18 || function == 20 || function == 23)) { tick(); }
    }

    private void decide(String text) {
        if (!lastDecision.equals(text)) { lastDecision = text; backend.decision(text); }
    }

    /** Called on the owned ASL task. A live native route is never cleared by this shutdown. */
    public synchronized void shutdown() {
        if (closed) { return; }
        closed = true;
        owner = null;
        snapshot = null;
        try { if (published && backend.ready() && backend.nativeStatus() == 0) { backend.restore(); } }
        finally { published = false; backend.stop(this); }
    }

    static final class Snapshot {
        final boolean active;
        final int main;
        final int direction;
        final int distance;
        final int exit;
        final String road;
        Snapshot(boolean active, int main, int direction, int distance, int exit, String road) {
            this.active = active; this.main = main; this.direction = direction;
            this.distance = distance; this.exit = exit; this.road = road;
        }
        private static final int MAX_LINE = 1024;
        private static final int MAX_ROAD_HEX = 768;
        static Snapshot parse(String line) throws Exception {
            String[] values = fields(line);
            return new Snapshot(number(values[0], 0, 1) == 1, number(values[1], 0, 255),
                number(values[2], 0, 255), number(values[3], -1, Integer.MAX_VALUE),
                number(values[4], 0, Integer.MAX_VALUE), roadText(values[5]));
        }
        private static String[] fields(String line) {
            if (line.length() > MAX_LINE) { throw new IllegalArgumentException("line too long"); }
            String[] names = {"active", "main", "dir", "distance_m", "exit", "road_hex"};
            String[] values = new String[names.length];
            StringTokenizer tokens = new StringTokenizer(line, " ");
            if (!tokens.nextToken().equals("guidance")) { throw new IllegalArgumentException("command"); }
            while (tokens.hasMoreTokens()) {
                String token = tokens.nextToken();
                int equals = token.indexOf('=');
                if (equals <= 0) { throw new IllegalArgumentException("field"); }
                int index = -1;
                for (int i = 0; i < names.length; i++) { if (names[i].equals(token.substring(0, equals))) { index = i; } }
                if (index < 0 || values[index] != null) { throw new IllegalArgumentException("unknown or duplicate field"); }
                values[index] = token.substring(equals + 1);
            }
            for (int i = 0; i < values.length; i++) { if (values[i] == null) { throw new IllegalArgumentException("missing field"); } }
            return values;
        }
        private static String roadText(String hex) throws Exception {
            if (hex.length() > MAX_ROAD_HEX || hex.length() % 2 != 0) { throw new IllegalArgumentException("road length"); }
            byte[] bytes = new byte[hex.length() / 2];
            for (int i = 0; i < bytes.length; i++) {
                int high = hexDigit(hex.charAt(2 * i));
                int low = hexDigit(hex.charAt(2 * i + 1));
                if (high < 0 || low < 0) { throw new IllegalArgumentException("road hex"); }
                bytes[i] = (byte) (high * 16 + low);
            }
            String road = new String(bytes, "UTF-8");
            byte[] roundTrip = road.getBytes("UTF-8");
            if (roundTrip.length != bytes.length) { throw new IllegalArgumentException("road UTF-8"); }
            for (int i = 0; i < bytes.length; i++) { if (bytes[i] != roundTrip[i]) { throw new IllegalArgumentException("road UTF-8"); } }
            return road;
        }
        private static int hexDigit(char value) {
            if (value >= '0' && value <= '9') { return value - '0'; }
            if (value >= 'a' && value <= 'f') { return value - 'a' + 10; }
            if (value >= 'A' && value <= 'F') { return value - 'A' + 10; }
            return -1;
        }
        private static int number(String text, int min, int max) {
            int value = Integer.parseInt(text);
            if (value < min || value > max) { throw new IllegalArgumentException("number range"); }
            return value;
        }
        void publish(Backend backend) {
            ManeuverDescriptor_Status maneuver = new ManeuverDescriptor_Status();
            maneuver.maneuver_1.mainElement = main;
            maneuver.maneuver_1.direction = direction;
            DistanceToNextManeuver_Status next = new DistanceToNextManeuver_Status();
            next.distanceToNextManeuver.unit = DistanceToNextManeuver_Status.DistanceToNextManeuver.UNIT_METERS;
            next.distanceToNextManeuver.distance = distance < 0 ? 0 : distance;
            next.validityInformation.distanceToNextManeuverValid = distance > 0 && main != 0 && main != 8 && main != 9 && main != 10;
            TurnToInfo_Status turn = new TurnToInfo_Status();
            turn.turnToInfo.setContent(road);
            turn.signPost.setContent(exit == 0 ? "" : String.valueOf(exit));
            RG_Status_Status status = new RG_Status_Status();
            status.rg_Status = RG_Status_Status.RG_STATUS_RG_ACTIVE;
            backend.send(23, maneuver);
            backend.send(18, next);
            backend.send(20, turn);
            backend.send(17, status);
        }
    }

    private static final class NativeBackend implements Backend, DSIServiceStateListener {
        private final BitStreamTransformer transformer = new BitStreamTransformer();
        private DSIServiceLocator locator;
        private Target target;
        private NativeGuidance owner;
        private DSIProxyDebugInterceptor debug;
        private volatile DSIBAP service;
        private volatile boolean available;
        private volatile boolean serviceRegistered;
        private volatile boolean stopped;
        private volatile Listener listener;
        private Timer timer;
        private int request;
        private int bytes;
        private volatile int generation;
        private boolean debugAdded;
        private boolean observerAdded;
        private boolean stateAdded;
        private boolean responseAdded;

        public void start(final NativeGuidance guide) {
            owner = guide;
            locator = ServiceManager.dsiServiceLocator;
            target = OwnedMhigTarget.target();
            if (locator == null || target == null) { throw new IllegalStateException("owned guidance framework unavailable"); }
            request = guide.getDSIServiceMethodId(DSIBAP.class, "request", new Class[]{Integer.TYPE, Integer.TYPE, Integer.TYPE, Integer.TYPE, Integer.TYPE});
            bytes = guide.getDSIServiceMethodId(DSIBAP.class, "requestByteSequence", new Class[]{Integer.TYPE, Integer.TYPE, Integer.TYPE, byte[].class});
            final int type = Utils.getTypeIndex(DSIBAP.class, RuntimeGeneratedConstants.SERVICE_TS_NS);
            debug = new DSIProxyDebugInterceptor() {
                public void invokeService(int caller, int serviceType, int instance, int method, Object[] arguments) {
                    if (type == serviceType && instance == 0) { guide.observedCaller(caller, method); }
                }
            };
            locator.addDebugInterceptor(debug); debugAdded = true;
            locator.addServiceInterceptor(DSIBAP.class, guide); observerAdded = true;
            locator.addServiceStateListener(DSIBAP.class, this); stateAdded = true;
            timer = de.vw.mib.widgets.internal.ServiceManager.timerManager.createTimer(0, 1000L, true,
                new Runnable() { public void run() { if (!stopped) { guide.tick(); } } }, Timer.TIMER_THREAD_INVOKER);
            timer.setName("owned MHIG guidance expiry");
            timer.start();
        }
        public void registered(String type, int instance) { if (instance == 0) { change(true); } }
        public void unregistered(String type, int instance) { if (instance == 0) { change(false); } }
        private void change(final boolean present) {
            final int version;
            synchronized (this) {
                if (stopped) { return; }
                version = ++generation;
                serviceRegistered = present;
                available = false;
            }
            if (!present) { owner.serviceLost(); }
            try {
                post(new Runnable() {
                    public void run() {
                        if (stopped || generation != version) { return; }
                        try {
                            unbind();
                            if (present) {
                                service = (DSIBAP) locator.getService(target, DSIBAP.class);
                                listener = new Listener(version);
                                locator.addResponseListener(target, DSIBAPListener.class, listener);
                                responseAdded = true;
                                service.getBAPState(50);
                            }
                        } catch (Throwable failure) { bindingFailed(failure); }
                    }
                });
            } catch (Throwable failure) { bindingFailed(failure); }
        }
        private void bindingFailed(Throwable failure) {
            synchronized (this) { available = false; serviceRegistered = false; generation++; }
            owner.serviceLost();
            decision("owned guidance binding refused: " + failure);
        }

        private void unbind() {
            available = false;
            if (responseAdded) { locator.removeResponseListener(target, DSIBAPListener.class, listener); responseAdded = false; }
            service = null;
            listener = null;
        }
        public synchronized void stop(NativeGuidance guide) {
            stopped = true; generation++;
            if (timer != null) { timer.stop(); timer = null; }
            if (locator == null) { return; }
            try { unbind(); }
            finally {
                try { if (stateAdded) { locator.removeServiceStateListener(DSIBAP.class, this); stateAdded = false; } }
                finally {
                    try { if (observerAdded) { locator.removeServiceInterceptor(DSIBAP.class, guide); observerAdded = false; } }
                    finally { if (debugAdded) { locator.removeDebugInterceptor(debug); debugAdded = false; } }
                }
            }
        }
        public void post(Runnable work) { OwnedMhigTarget.post(work); }
        public long now() { return EventClock.millis(); }
        public boolean ready() { return !stopped && serviceRegistered && available && service != null; }
        public int targetId() { return target.getTargetId(); }
        public int requestMethod() { return request; }
        public int byteMethod() { return bytes; }
        public int nativeStatus() {
            de.vw.mib.asl.internal.bap.ServiceManager manager = de.vw.mib.asl.internal.bap.ServiceManager.serviceManager;
            if (manager == null || !(manager.bapDispatcher instanceof BAPDispatcherTarget)) { return -1; }
            BAPLogicalControlUnit lcu = ((BAPDispatcherTarget) manager.bapDispatcher).getLogicalControlUnit(50);
            if (!(lcu instanceof AbstractBAPFunctionControlUnit)) { return -1; }
            AbstractBAPDataPool pool = ((AbstractBAPFunctionControlUnit) lcu).getContextDataPool();
            if (pool == null || pool.get(17) == null) { return -1; }
            BAPEntity value = pool.get(17).getLastValidValue();
            if (!(value instanceof RG_Status_Status)) { return -1; }
            int status = ((RG_Status_Status) value).rg_Status;
            return status == 0 || status == 1 ? status : -1;
        }
        public void send(int function, BAPEntity entity) {
            if (!ready() || nativeStatus() != 0) { throw new IllegalStateException("native guidance ownership changed"); }
            if (function == RG_STATUS) { service.request(50, function, 0, 7, transformer.toInteger(entity, 8)); }
            else { service.requestByteSequence(50, function, 7, transformer.toByteArray(entity)); }
        }
        public void restore() {
            if (!ready() || nativeStatus() != 0) { return; }
            de.vw.mib.asl.internal.bap.ServiceManager manager = de.vw.mib.asl.internal.bap.ServiceManager.serviceManager;
            int[] functions = {17, 23, 18, 20};
            for (int i = 0; i < functions.length; i++) { manager.bapDispatcher.processDatapoolChange(50, functions[i], -1); }
        }
        public void decision(String text) { LsdExtender.trace(" " + EventClock.stamp() + " " + text); }
        private final class Listener implements DSIBAPListener {
            private final int version;
            Listener(int version) { this.version = version; }
            private boolean current() { return !stopped && serviceRegistered && version == generation && listener == this; } // NOPMD CompareObjectsWithEquals - callback epoch identity.
            public void bapStateStatus(int lcu, int state) {
                final boolean ready;
                synchronized (NativeBackend.this) {
                    if (lcu != 50 || !current()) { return; }
                    ready = state == DSIBAP.BAPSTACKSTATE_READY;
                    available = ready;
                }
                if (!ready) { owner.serviceLost(); }
                owner.tick();
            }
            public void asyncException(int code, String text, int requestType) {
                synchronized (NativeBackend.this) {
                    if (!current()) { return; }
                    available = false;
                }
                owner.serviceLost();
                decision("owned guidance DSI refusal " + code);
            }
            public void indication(int lcu, int function, int type, int dataType, int value) { }
            public void indicationVoid(int lcu, int function, int type) { }
            public void indicationByteSequence(int lcu, int function, int type, byte[] value) { }
            public void indicationError(int lcu, int function, int error) { }
            public void acknowledge(int lcu, int function, int type) { }
        }

    }
}
