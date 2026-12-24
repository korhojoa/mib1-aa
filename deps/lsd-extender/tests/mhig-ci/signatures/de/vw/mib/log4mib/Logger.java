// SPDX-License-Identifier: GPL-3.0-only
package de.vw.mib.log4mib;

public interface Logger {
    public abstract de.vw.mib.log4mib.LogMessage error(int arg0);
    public abstract void error(int arg0, java.lang.String arg1);
    public abstract void error(int arg0, java.lang.String arg1, java.lang.Throwable arg2);
    public abstract de.vw.mib.log4mib.LogMessage normal(int arg0);
    public abstract void normal(int arg0, java.lang.String arg1);
    public abstract de.vw.mib.log4mib.LogMessage trace(int arg0);
    public abstract void trace(int arg0, java.lang.String arg1);
}
