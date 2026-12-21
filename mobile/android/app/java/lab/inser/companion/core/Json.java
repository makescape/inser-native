package lab.inser.companion.core;

import java.util.ArrayList;
import java.util.Collections;
import java.util.Iterator;
import java.util.LinkedHashMap;
import java.util.List;
import java.util.Map;

/**
 * Lecteur JSON strict, sans dépendance, identique sur JVM et Android.
 *
 * <p>Refuse les clés en double, le contenu après la valeur, les caractères de contrôle, les zéros
 * de tête, les entiers hors de {@code long} et une profondeur ou une taille excessive. Les objets
 * sont des {@link LinkedHashMap} non modifiables, les tableaux des {@link List} non modifiables, les
 * entiers des {@link Long}, les autres nombres des {@link Double}, {@code null} vaut {@link #NULL}.
 */
public final class Json {
    public static final Object NULL = new Object() {
        @Override
        public String toString() {
            return "null";
        }
    };

    public static final int MAX_DEPTH = 32;
    public static final int MAX_CHARS = 1 << 20;

    /** Décodage refusé. Le message ne cite jamais le contenu lu. */
    public static final class JsonException extends Exception {
        public JsonException(String message) {
            super(message);
        }
    }

    private final String s;
    private int i;

    private Json(String s) {
        this.s = s;
    }

    public static Object parse(String text) throws JsonException {
        if (text == null) {
            throw new JsonException("texte absent");
        }
        if (text.length() > MAX_CHARS) {
            throw new JsonException("document trop long");
        }
        Json p = new Json(text);
        p.space();
        Object v = p.value(0);
        p.space();
        if (p.i != text.length()) {
            throw new JsonException("contenu après la valeur à " + p.i);
        }
        return v;
    }

    private void space() {
        while (i < s.length()) {
            char c = s.charAt(i);
            if (c == ' ' || c == '\t' || c == '\n' || c == '\r') {
                i++;
            } else {
                break;
            }
        }
    }

    private JsonException fail(String what) {
        return new JsonException(what + " à " + i);
    }

    private Object value(int depth) throws JsonException {
        if (depth > MAX_DEPTH) {
            throw fail("profondeur excessive");
        }
        if (i >= s.length()) {
            throw fail("fin inattendue");
        }
        char c = s.charAt(i);
        switch (c) {
            case '{':
                return object(depth);
            case '[':
                return array(depth);
            case '"':
                return string();
            case 't':
                return word("true", Boolean.TRUE);
            case 'f':
                return word("false", Boolean.FALSE);
            case 'n':
                return word("null", NULL);
            default:
                if (c == '-' || (c >= '0' && c <= '9')) {
                    return number();
                }
                throw fail("valeur inattendue");
        }
    }

    private Object word(String w, Object v) throws JsonException {
        if (!s.startsWith(w, i)) {
            throw fail("mot inconnu");
        }
        i += w.length();
        return v;
    }

    private Map<String, Object> object(int depth) throws JsonException {
        i++;
        LinkedHashMap<String, Object> m = new LinkedHashMap<String, Object>();
        space();
        if (i < s.length() && s.charAt(i) == '}') {
            i++;
            return Collections.unmodifiableMap(m);
        }
        while (true) {
            space();
            if (i >= s.length() || s.charAt(i) != '"') {
                throw fail("clé attendue");
            }
            String k = string();
            if (m.containsKey(k)) {
                throw fail("clé en double");
            }
            space();
            if (i >= s.length() || s.charAt(i) != ':') {
                throw fail("deux-points attendu");
            }
            i++;
            space();
            m.put(k, value(depth + 1));
            space();
            if (i >= s.length()) {
                throw fail("objet non fermé");
            }
            char c = s.charAt(i++);
            if (c == '}') {
                return Collections.unmodifiableMap(m);
            }
            if (c != ',') {
                throw fail("virgule attendue");
            }
        }
    }

    private List<Object> array(int depth) throws JsonException {
        i++;
        ArrayList<Object> a = new ArrayList<Object>();
        space();
        if (i < s.length() && s.charAt(i) == ']') {
            i++;
            return Collections.unmodifiableList(a);
        }
        while (true) {
            space();
            a.add(value(depth + 1));
            space();
            if (i >= s.length()) {
                throw fail("tableau non fermé");
            }
            char c = s.charAt(i++);
            if (c == ']') {
                return Collections.unmodifiableList(a);
            }
            if (c != ',') {
                throw fail("virgule attendue");
            }
        }
    }

    private String string() throws JsonException {
        i++;
        StringBuilder b = new StringBuilder();
        while (true) {
            if (i >= s.length()) {
                throw fail("chaîne non fermée");
            }
            char c = s.charAt(i++);
            if (c == '"') {
                return b.toString();
            }
            if (c < 0x20) {
                throw fail("caractère de contrôle");
            }
            if (c != '\\') {
                b.append(c);
                continue;
            }
            if (i >= s.length()) {
                throw fail("échappement incomplet");
            }
            char e = s.charAt(i++);
            switch (e) {
                case '"':
                case '\\':
                case '/':
                    b.append(e);
                    break;
                case 'b':
                    b.append('\b');
                    break;
                case 'f':
                    b.append('\f');
                    break;
                case 'n':
                    b.append('\n');
                    break;
                case 'r':
                    b.append('\r');
                    break;
                case 't':
                    b.append('\t');
                    break;
                case 'u':
                    if (i + 4 > s.length()) {
                        throw fail("échappement unicode incomplet");
                    }
                    int code = 0;
                    for (int k = 0; k < 4; k++) {
                        int d = Character.digit(s.charAt(i++), 16);
                        if (d < 0) {
                            throw fail("échappement unicode invalide");
                        }
                        code = code * 16 + d;
                    }
                    b.append((char) code);
                    break;
                default:
                    throw fail("échappement inconnu");
            }
        }
    }

    private Object number() throws JsonException {
        int start = i;
        if (s.charAt(i) == '-') {
            i++;
        }
        int digits = i;
        while (i < s.length() && Character.isDigit(s.charAt(i)) && s.charAt(i) < 128) {
            i++;
        }
        if (i == digits) {
            throw fail("chiffre attendu");
        }
        if (i - digits > 1 && s.charAt(digits) == '0') {
            throw fail("zéro de tête");
        }
        boolean integral = true;
        if (i < s.length() && s.charAt(i) == '.') {
            integral = false;
            i++;
            int f = i;
            while (i < s.length() && s.charAt(i) >= '0' && s.charAt(i) <= '9') {
                i++;
            }
            if (i == f) {
                throw fail("décimale attendue");
            }
        }
        if (i < s.length() && (s.charAt(i) == 'e' || s.charAt(i) == 'E')) {
            integral = false;
            i++;
            if (i < s.length() && (s.charAt(i) == '+' || s.charAt(i) == '-')) {
                i++;
            }
            int f = i;
            while (i < s.length() && s.charAt(i) >= '0' && s.charAt(i) <= '9') {
                i++;
            }
            if (i == f) {
                throw fail("exposant attendu");
            }
        }
        String text = s.substring(start, i);
        if (integral) {
            try {
                return Long.valueOf(Long.parseLong(text));
            } catch (NumberFormatException ex) {
                throw fail("entier hors limite");
            }
        }
        return Double.valueOf(Double.parseDouble(text));
    }

    // ---------- écriture ----------

    /** Encode une valeur produite par {@link #parse} ou construite avec Map, List, String, nombres. */
    public static String write(Object v) {
        StringBuilder b = new StringBuilder();
        write(b, v);
        return b.toString();
    }

    private static void write(StringBuilder b, Object v) {
        if (v == null || v == NULL) {
            b.append("null");
        } else if (v instanceof String) {
            quote(b, (String) v);
        } else if (v instanceof Boolean || v instanceof Long || v instanceof Integer) {
            b.append(v.toString());
        } else if (v instanceof Double) {
            b.append(v.toString());
        } else if (v instanceof Map) {
            b.append('{');
            boolean first = true;
            for (Object o : ((Map<?, ?>) v).entrySet()) {
                Map.Entry<?, ?> e = (Map.Entry<?, ?>) o;
                if (!first) {
                    b.append(',');
                }
                first = false;
                quote(b, String.valueOf(e.getKey()));
                b.append(':');
                write(b, e.getValue());
            }
            b.append('}');
        } else if (v instanceof List) {
            b.append('[');
            Iterator<?> it = ((List<?>) v).iterator();
            while (it.hasNext()) {
                write(b, it.next());
                if (it.hasNext()) {
                    b.append(',');
                }
            }
            b.append(']');
        } else {
            throw new IllegalArgumentException("type non encodable");
        }
    }

    private static void quote(StringBuilder b, String s) {
        b.append('"');
        for (int k = 0; k < s.length(); k++) {
            char c = s.charAt(k);
            switch (c) {
                case '"':
                    b.append("\\\"");
                    break;
                case '\\':
                    b.append("\\\\");
                    break;
                case '\n':
                    b.append("\\n");
                    break;
                case '\r':
                    b.append("\\r");
                    break;
                case '\t':
                    b.append("\\t");
                    break;
                default:
                    if (c < 0x20) {
                        b.append(String.format("\\u%04x", (int) c));
                    } else {
                        b.append(c);
                    }
            }
        }
        b.append('"');
    }

    // ---------- comparaison du contrat ----------

    /**
     * Règle de {@code mobile/contract/README.md} : chaque champ présent dans {@code expected} est
     * conservé à l'identique, les tableaux sont complets (même longueur, éléments comparés un à un).
     */
    public static boolean contains(Object expected, Object actual) {
        if (expected instanceof Map) {
            if (!(actual instanceof Map)) {
                return false;
            }
            Map<?, ?> a = (Map<?, ?>) actual;
            for (Map.Entry<?, ?> e : ((Map<?, ?>) expected).entrySet()) {
                if (!a.containsKey(e.getKey()) || !contains(e.getValue(), a.get(e.getKey()))) {
                    return false;
                }
            }
            return true;
        }
        if (expected instanceof List) {
            if (!(actual instanceof List)) {
                return false;
            }
            List<?> x = (List<?>) expected;
            List<?> y = (List<?>) actual;
            if (x.size() != y.size()) {
                return false;
            }
            for (int k = 0; k < x.size(); k++) {
                if (!contains(x.get(k), y.get(k))) {
                    return false;
                }
            }
            return true;
        }
        if (expected instanceof Integer) {
            expected = Long.valueOf(((Integer) expected).longValue());
        }
        if (actual instanceof Integer) {
            actual = Long.valueOf(((Integer) actual).longValue());
        }
        return expected == null ? actual == null : expected.equals(actual);
    }
}
