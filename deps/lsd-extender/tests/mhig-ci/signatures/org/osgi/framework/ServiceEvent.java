// SPDX-License-Identifier: GPL-3.0-only
package org.osgi.framework;

public class ServiceEvent extends java.util.EventObject {
    public static final int REGISTERED = 1;
    private static final long serialVersionUID = 1L;
    private final int type;

    public ServiceEvent(int type, ServiceReference reference) {
        super(reference);
        this.type = type;
    }

    public int getType() {
        return type;
    }
}
