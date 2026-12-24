// SPDX-License-Identifier: GPL-3.0-only
package de.vw.mib.datapool;

public interface ModelDatapool {
    public abstract boolean getBoolean(int arg0);
    public abstract float getFloat(int arg0);
    public abstract void setBoolean(int arg0, boolean arg1);
    public abstract void registerObserver(int arg0, de.vw.mib.datapool.ModelDatapoolObserver arg1);
    public abstract void registerObserver(int arg0, de.vw.mib.datapool.ModelDatapoolObserver arg1, boolean arg2);
    public abstract void unregisterObserver(int arg0, de.vw.mib.datapool.ModelDatapoolObserver arg1);
}
