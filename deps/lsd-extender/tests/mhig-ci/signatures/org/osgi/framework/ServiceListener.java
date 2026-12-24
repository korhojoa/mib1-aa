// SPDX-License-Identifier: GPL-3.0-only
package org.osgi.framework;

public interface ServiceListener extends java.util.EventListener {
    public abstract void serviceChanged(org.osgi.framework.ServiceEvent arg0);
}
