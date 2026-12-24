// SPDX-License-Identifier: GPL-3.0-only
package de.vw.mib.bap.mqbab.generated.navsd.serializer;

public final class DistanceToNextManeuver_Status implements de.vw.mib.bap.datatypes.BAPEntity {
    public final de.vw.mib.bap.mqbab.generated.navsd.serializer.DistanceToNextManeuver_Status.DistanceToNextManeuver distanceToNextManeuver = null;
    public final de.vw.mib.bap.mqbab.generated.navsd.serializer.DistanceToNextManeuver_Status.ValidityInformation validityInformation = null;
    public DistanceToNextManeuver_Status() {}
    public DistanceToNextManeuver_Status(de.vw.mib.bap.stream.BitStream arg0) {}
    public java.lang.String toString() { throw new UnsupportedOperationException(); }
    public void serialize(de.vw.mib.bap.stream.BitStream arg0) { throw new UnsupportedOperationException(); }
    public static final class DistanceToNextManeuver implements de.vw.mib.bap.datatypes.BAPEntity {
        public int distance;
        public int unit;
        public static final int UNIT_METERS = 0;
        public DistanceToNextManeuver() {}
        public DistanceToNextManeuver(de.vw.mib.bap.stream.BitStream arg0) {}
        public java.lang.String toString() { throw new UnsupportedOperationException(); }
        public void serialize(de.vw.mib.bap.stream.BitStream arg0) { throw new UnsupportedOperationException(); }
    }
    public static final class ValidityInformation implements de.vw.mib.bap.datatypes.BAPEntity {
        public boolean distanceToNextManeuverValid;
        public ValidityInformation() {}
        public ValidityInformation(de.vw.mib.bap.stream.BitStream arg0) {}
        public java.lang.String toString() { throw new UnsupportedOperationException(); }
        public void serialize(de.vw.mib.bap.stream.BitStream arg0) { throw new UnsupportedOperationException(); }
    }
}
