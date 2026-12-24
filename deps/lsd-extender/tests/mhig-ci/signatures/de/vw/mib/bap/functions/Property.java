// SPDX-License-Identifier: GPL-3.0-only
package de.vw.mib.bap.functions;

public interface Property extends de.vw.mib.bap.functions.BAPFunction {
    public abstract void getProperty(de.vw.mib.bap.stream.BitStream arg0, de.vw.mib.bap.functions.RequestContext arg1);
}
