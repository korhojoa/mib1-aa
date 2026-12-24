// SPDX-License-Identifier: GPL-3.0-only
package de.vw.mib.bap.functions;

public interface RequestContext {
    public abstract void status(de.vw.mib.bap.datatypes.BAPEntity arg0);
    public abstract de.vw.mib.bap.functions.RequestContext copy();
}
