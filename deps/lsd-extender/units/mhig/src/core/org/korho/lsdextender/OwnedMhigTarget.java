package org.korho.lsdextender;

import de.vw.mib.asl.framework.internal.framework.ServiceManager;
import de.vw.mib.genericevents.EventGeneric;
import de.vw.mib.genericevents.GenericEvents;
import de.vw.mib.genericevents.Target;
import java.util.Vector;

/** A separately registered target and bounded work queue on the native ASL task. */
public final class OwnedMhigTarget implements Target {
    private static final int WORK_EVENT = 101;
    private static final int MAX_WORK = 64;
    private static OwnedMhigTarget installed;
    private final GenericEvents main;
    private final Vector pending = new Vector();
    private final Vector cleanup = new Vector();
    private int id;
    private boolean closed;

    private OwnedMhigTarget(GenericEvents main) { this.main = main; }

    public static synchronized boolean start() throws Exception {
        if (installed != null) { return true; }
        GenericEvents main = ServiceManager.eventMain;
        if (main == null || main.getEventDispatcher().getTask(ServiceManager.TASK_HSM) == null) { return false; }
        OwnedMhigTarget target = new OwnedMhigTarget(main);
        try { main.getEventDispatcher().registerTarget(target, ServiceManager.TASK_HSM); }
        catch (Exception failed) {
            if (main.getEventDispatcher().getTarget(target.id) == target) { // NOPMD CompareObjectsWithEquals - exact registration ownership.
                main.getEventDispatcher().unregisterTarget(target.id);
            }
            throw failed;
        }
        installed = target; // NOPMD UnusedAssignment - post() reads the published target before queued dispatch.
        try {
            post(new Runnable() {
                public void run() {
                    LsdExtender.start("own ASL target");
                    VehicleFeed.start(target());
                }
            });
        } catch (RuntimeException failed) {
            main.getEventDispatcher().unregisterTarget(target.id);
            installed = null;
            throw failed;
        }
        return true;
    }

    public static synchronized Target target() { return installed; }

    /** Post only to our target. REGISTERED itself is not an ASL thread switch. */
    public static void post(Runnable work) {
        OwnedMhigTarget target;
        synchronized (OwnedMhigTarget.class) { target = installed; }
        if (target == null) { throw new IllegalStateException("own MHIG target unavailable"); }
        synchronized (target) {
            if (target.closed || target.pending.size() >= MAX_WORK) { throw new IllegalStateException("own MHIG queue unavailable"); }
            target.pending.addElement(work);
            try {
                EventGeneric event = target.main.getEventFactory().newEvent(target.id, target.id, WORK_EVENT);
                target.main.getEventDispatcher().sendSafe(event);
            } catch (Throwable failed) {
                target.pending.removeElement(work);
                throw new IllegalStateException("own MHIG dispatch failed: " + failed);
            }
        }
    }

    /** Register only our consumer's cleanup; called on the owned ASL task. */
    public static synchronized void onShutdown(Runnable work) {
        if (installed == null || installed.closed) { throw new IllegalStateException("own MHIG target unavailable"); }
        installed.cleanup.addElement(work);
    }

    /** Queue consumer cleanup and target retirement on the native ASL task. */
    public static void shutdown() {
        final OwnedMhigTarget target;
        synchronized (OwnedMhigTarget.class) { target = installed; }
        if (target != null) { post(new Runnable() { public void run() { target.close(); } }); }
    }

    private void close() {
        synchronized (this) { if (closed) { return; } closed = true; pending.removeAllElements(); }
        for (int i = 0; i < cleanup.size(); i++) {
            try { ((Runnable) cleanup.elementAt(i)).run(); }
            catch (Throwable failed) { LsdExtender.trace(" own MHIG cleanup failed: " + failed); }
        }
        try {
            if (main.getEventDispatcher().getTarget(id) == this) { // NOPMD CompareObjectsWithEquals - exact registration ownership.
                main.getEventDispatcher().unregisterTarget(id);
            } else { LsdExtender.trace(" own MHIG target identity changed; foreign target preserved"); }
        } catch (Throwable failed) { LsdExtender.trace(" own MHIG target removal failed: " + failed); }
        synchronized (OwnedMhigTarget.class) { installed = null; }
    }

    public GenericEvents getMainObject() { return main; }
    public int getTargetId() { return id; }
    public void setTargetId(int value) { id = value; }
    public void gotEvent(EventGeneric event) {
        if (event.getReceiverEventId() != WORK_EVENT) { return; }
        Runnable work;
        synchronized (this) {
            if (closed || pending.isEmpty()) { return; }
            work = (Runnable) pending.elementAt(0); pending.removeElementAt(0);
        }
        try { work.run(); }
        catch (Throwable failed) { LsdExtender.trace(" own MHIG work failed: " + failed); }
    }
}
