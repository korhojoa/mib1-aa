// SPDX-License-Identifier: GPL-3.0-only
package org.dsi.ifc.keypanel;

public interface DSIKeyPanelListener extends org.dsi.ifc.base.DSIListener {
    public abstract void updateKey(int arg0, int arg1, int arg2, int arg3);
    public abstract void updateEncoder(int arg0, int arg1, int arg2, int arg3);
    public abstract void updateDisplayTurnMechStatus(int arg0, int arg1);
    public abstract void updateRecognizerLanguage(int arg0, java.lang.String arg1, int arg2);
    public abstract void updateRecognizerMode(int arg0, int arg1, int arg2);
    public abstract void updateCharacterEvent(int arg0, java.lang.String arg1, int arg2);
    public abstract void updateGesture(int arg0, int arg1, int arg2, int arg3, int arg4, int arg5, int arg6, int arg7);
    public abstract void genericSettingResponse(int arg0, int arg1, int arg2);
    public abstract void updateProximity(int arg0, int arg1, int arg2);
    public abstract void lastKey(int arg0, int arg1, int arg2);
}
