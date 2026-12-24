// SPDX-License-Identifier: GPL-3.0-only
package de.vw.mib.log4mib;

public interface LogMessage {
    public abstract de.vw.mib.log4mib.LogMessage append(boolean arg0);
    public abstract de.vw.mib.log4mib.LogMessage append(char arg0);
    public abstract de.vw.mib.log4mib.LogMessage append(double arg0);
    public abstract de.vw.mib.log4mib.LogMessage append(float arg0);
    public abstract de.vw.mib.log4mib.LogMessage append(int arg0);
    public abstract de.vw.mib.log4mib.LogMessage append(int arg0, int arg1);
    public abstract de.vw.mib.log4mib.LogMessage append(de.vw.mib.log4mib.Loggable arg0);
    public abstract de.vw.mib.log4mib.LogMessage append(long arg0);
    public abstract de.vw.mib.log4mib.LogMessage append(java.lang.Object arg0);
    public abstract de.vw.mib.log4mib.LogMessage append(java.lang.String arg0);
    public abstract void log();
}
