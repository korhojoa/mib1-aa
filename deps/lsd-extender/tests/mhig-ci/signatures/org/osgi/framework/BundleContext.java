// SPDX-License-Identifier: GPL-3.0-only
package org.osgi.framework;

public interface BundleContext {
    public abstract java.lang.String getProperty(java.lang.String arg0);
    public abstract void addServiceListener(org.osgi.framework.ServiceListener arg0, java.lang.String arg1) throws org.osgi.framework.InvalidSyntaxException;
    public abstract void addServiceListener(org.osgi.framework.ServiceListener arg0);
    public abstract void removeServiceListener(org.osgi.framework.ServiceListener arg0);
    public abstract org.osgi.framework.ServiceReference getServiceReference(java.lang.String arg0);
    public abstract java.lang.Object getService(org.osgi.framework.ServiceReference arg0);
    public abstract boolean ungetService(org.osgi.framework.ServiceReference arg0);
}
