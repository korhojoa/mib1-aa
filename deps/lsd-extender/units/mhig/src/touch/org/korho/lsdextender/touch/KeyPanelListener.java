package org.korho.lsdextender.touch;

import org.dsi.ifc.keypanel.DSIKeyPanelListener;

/** Our typed, passive notification receiver, never a native listener replacement. */
public final class KeyPanelListener implements DSIKeyPanelListener {
    private static final int VALID = 1;
    private volatile boolean closed;
    public void close() { closed = true; }
    public void updateKey(int keyboard, int key, int state, int valid) {
        if (!closed && valid == VALID) {
            try { KeyPanelFeed.key(keyboard, key, state); }
            catch (Throwable ignored) { /* Native delivery is independent. */ }
        }
    }
    public void updateEncoder(int keyboard, int encoder, int increment, int valid) {
        if (!closed && valid == VALID) {
            try { KeyPanelFeed.encoder(keyboard, encoder, increment); }
            catch (Throwable ignored) { /* Native delivery is independent. */ }
        }
    }
    public void updateGesture(int keyboard, int gesture, int x, int y, int p1, int p2, int p3, int valid) {
        if (!closed && valid == VALID) {
            try { KeyPanelFeed.gesture(keyboard, gesture, x, y, p1, p2, p3); }
            catch (Throwable ignored) { /* Native delivery is independent. */ }
        }
    }
    public void updateDisplayTurnMechStatus(int status, int valid) { }
    public void updateRecognizerLanguage(int keyboard, String language, int valid) { }
    public void updateRecognizerMode(int keyboard, int mode, int valid) { }
    public void updateCharacterEvent(int keyboard, String text, int valid) { }
    public void genericSettingResponse(int keyboard, int setting, int value) { }
    public void updateProximity(int keyboard, int proximity, int valid) { }
    public void lastKey(int keyboard, int key, int state) { }
    public void asyncException(int request, String message, int type) { }
}
