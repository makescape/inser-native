package lab.inser.companion.app;

import android.content.res.Resources;

import java.util.EnumMap;
import java.util.Map;

import lab.inser.companion.core.Msg;
import lab.inser.companion.core.Text;

/** Résout un {@link Text} avec les ressources de la langue courante (anglais puis français). */
final class Labels {
    private final Resources res;
    private final String pkg;
    private final Map<Msg, Integer> ids = new EnumMap<Msg, Integer>(Msg.class);

    Labels(Resources res, String pkg) {
        this.res = res;
        this.pkg = pkg;
    }

    String get(Text t) {
        if (t == null) {
            return "";
        }
        if (t.msg == null) {
            return t.raw;
        }
        Object[] args = new Object[t.args.length];
        for (int k = 0; k < args.length; k++) {
            Object a = t.args[k];
            args[k] = a instanceof Text ? get((Text) a) : a;
        }
        return res.getString(id(t.msg), args);
    }

    String get(Msg m) {
        return res.getString(id(m));
    }

    private int id(Msg m) {
        Integer id = ids.get(m);
        if (id == null) {
            int found = res.getIdentifier(m.res(), "string", pkg);
            if (found == 0) {
                throw new IllegalStateException("libellé absent : " + m.res());
            }
            id = Integer.valueOf(found);
            ids.put(m, id);
        }
        return id.intValue();
    }
}
