package lab.inser.companion.core;

import java.util.ArrayList;
import java.util.Collections;
import java.util.List;
import java.util.Map;
import java.util.regex.Pattern;

import lab.inser.companion.core.Json.JsonException;

/**
 * Lecture typée et stricte d'un objet JSON. Un champ requis absent ou mal typé refuse tout le
 * décodage. Les champs inconnus sont ignorés (contrat v1 : l'hôte peut ajouter des champs
 * facultatifs), sauf dans une alerte.
 */
public final class Obj {
    /** Identités opaques du contrat : {@code [a-z0-9-]}, bornées. */
    public static final Pattern OPAQUE = Pattern.compile("[a-z0-9][a-z0-9-]{0,63}");
    public static final long U32_MAX = 0xFFFFFFFFL;

    private final Map<String, Object> m;

    private Obj(Map<String, Object> m) {
        this.m = m;
    }

    @SuppressWarnings("unchecked")
    public static Obj of(Object v) throws JsonException {
        if (!(v instanceof Map)) {
            throw new JsonException("objet attendu");
        }
        return new Obj((Map<String, Object>) v);
    }

    public static Obj parse(String text) throws JsonException {
        return of(Json.parse(text));
    }

    public Map<String, Object> raw() {
        return m;
    }

    public boolean has(String k) {
        return m.containsKey(k) && m.get(k) != Json.NULL;
    }

    public java.util.Set<String> keys() {
        return m.keySet();
    }

    private Object need(String k) throws JsonException {
        if (!has(k)) {
            throw new JsonException("champ requis absent : " + k);
        }
        return m.get(k);
    }

    public String str(String k) throws JsonException {
        Object v = need(k);
        if (!(v instanceof String)) {
            throw new JsonException("texte attendu : " + k);
        }
        return (String) v;
    }

    public String id(String k) throws JsonException {
        return opaque(str(k), k);
    }

    public static String opaque(String v, String what) throws JsonException {
        if (v == null || !OPAQUE.matcher(v).matches()) {
            throw new JsonException("identifiant non opaque : " + what);
        }
        return v;
    }

    public static boolean isOpaque(String v) {
        return v != null && OPAQUE.matcher(v).matches();
    }

    public long num(String k) throws JsonException {
        Object v = need(k);
        if (!(v instanceof Long)) {
            throw new JsonException("entier attendu : " + k);
        }
        return ((Long) v).longValue();
    }

    /** Entier naturel sur 32 bits, comme les {@code u32} du contrat Rust. */
    public long u32(String k) throws JsonException {
        long v = num(k);
        if (v < 0 || v > U32_MAX) {
            throw new JsonException("entier hors borne : " + k);
        }
        return v;
    }

    public long u64(String k) throws JsonException {
        long v = num(k);
        if (v < 0) {
            throw new JsonException("entier négatif : " + k);
        }
        return v;
    }

    public boolean bool(String k) throws JsonException {
        Object v = need(k);
        if (!(v instanceof Boolean)) {
            throw new JsonException("booléen attendu : " + k);
        }
        return ((Boolean) v).booleanValue();
    }

    public Obj obj(String k) throws JsonException {
        return of(need(k));
    }

    @SuppressWarnings("unchecked")
    public List<Object> arr(String k) throws JsonException {
        Object v = need(k);
        if (!(v instanceof List)) {
            throw new JsonException("tableau attendu : " + k);
        }
        return (List<Object>) v;
    }

    public List<Obj> objs(String k) throws JsonException {
        List<Obj> out = new ArrayList<Obj>();
        for (Object o : arr(k)) {
            out.add(of(o));
        }
        return out;
    }

    public List<String> strs(String k) throws JsonException {
        List<String> out = new ArrayList<String>();
        for (Object o : arr(k)) {
            if (!(o instanceof String)) {
                throw new JsonException("texte attendu dans " + k);
            }
            out.add((String) o);
        }
        return Collections.unmodifiableList(out);
    }

    public List<String> ids(String k) throws JsonException {
        List<String> out = strs(k);
        for (String s : out) {
            opaque(s, k);
        }
        return out;
    }

    public String optStr(String k) throws JsonException {
        return has(k) ? str(k) : null;
    }

    public String optId(String k) throws JsonException {
        return has(k) ? id(k) : null;
    }

    public Long optU32(String k) throws JsonException {
        return has(k) ? Long.valueOf(u32(k)) : null;
    }

    public Obj optObj(String k) throws JsonException {
        return has(k) ? obj(k) : null;
    }
}
