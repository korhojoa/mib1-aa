// SPDX-License-Identifier: GPL-3.0-only
package de.vw.mib.bap.mqbab.generated.navsd.serializer;

public final class ManeuverDescriptor_Status implements de.vw.mib.bap.datatypes.BAPEntity {
    public final de.vw.mib.bap.mqbab.generated.navsd.serializer.ManeuverDescriptor_Status.Maneuver_1 maneuver_1 = null;
    public ManeuverDescriptor_Status() {}
    public ManeuverDescriptor_Status(de.vw.mib.bap.stream.BitStream arg0) {}
    public java.lang.String toString() { throw new UnsupportedOperationException(); }
    public void serialize(de.vw.mib.bap.stream.BitStream arg0) { throw new UnsupportedOperationException(); }
    public static final class Maneuver_1 implements de.vw.mib.bap.datatypes.BAPEntity {
        public int mainElement;
        public int direction;
        public Maneuver_1() {}
        public Maneuver_1(de.vw.mib.bap.stream.BitStream arg0) {}
        public java.lang.String toString() { throw new UnsupportedOperationException(); }
        public void serialize(de.vw.mib.bap.stream.BitStream arg0) { throw new UnsupportedOperationException(); }
    }
}
