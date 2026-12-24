// SPDX-License-Identifier: GPL-3.0-only
package de.vw.mib.animation.animations;

public interface Animation extends java.lang.Cloneable {
    public abstract void start(int arg0, int arg1);
    public abstract void stop();
    public abstract void run(int arg0, int arg1);
}
