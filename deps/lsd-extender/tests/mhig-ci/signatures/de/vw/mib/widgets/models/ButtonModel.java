// SPDX-License-Identifier: GPL-3.0-only
package de.vw.mib.widgets.models;

public interface ButtonModel extends de.vw.mib.widgets.models.AbstractButtonModel,de.vw.mib.widgets.interfaces.SWYSButtonAccessible {
    public abstract de.vw.mib.graphics.image.Image[] get_imagesState();
    public abstract void set_imagesState(de.vw.mib.graphics.image.Image[] arg0);
}
