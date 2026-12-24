// SPDX-License-Identifier: GPL-3.0-only
package de.vw.mib.graphics.internal;

public abstract class AbstractColor implements java.lang.Cloneable,java.io.Serializable {
    protected AbstractColor() {}
    public java.lang.Object clone() { throw new UnsupportedOperationException(); }
    public abstract int hashCode();
    public abstract boolean equals(java.lang.Object arg0);
    public abstract java.lang.String toString();
}
