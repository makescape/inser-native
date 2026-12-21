package lab.inser.companion.core;

import java.util.ArrayList;
import java.util.Arrays;
import java.util.Collections;
import java.util.LinkedHashMap;
import java.util.List;
import java.util.Map;

import lab.inser.companion.core.Json.JsonException;

/**
 * Types du client pour {@code inser.mobile/1}. {@link #verify(String)} compare ces constantes à
 * {@code mobile/contract/v1/contract.json}, embarqué tel quel dans l'APK par la construction.
 */
public final class Contract {
    public static final String VERSION = "inser.mobile/1";

    public static final String SESSIONS_READ = "sessions.read";
    public static final String THREAD_READ = "thread.read";
    public static final String DIFF_READ = "diff.read";
    public static final String DECISION_ONCE = "decision.once";

    /** Ordre du contrat Rust (`Capability::ALL`). */
    public static final List<String> CAPABILITIES = Collections.unmodifiableList(
            Arrays.asList(SESSIONS_READ, THREAD_READ, DIFF_READ, DECISION_ONCE));

    public static final String HELLO = "mobile_hello";
    public static final String SESSIONS = "mobile_sessions";
    public static final String SNAPSHOT = "mobile_snapshot";
    public static final String EVENTS = "mobile_events";
    public static final String REQUEST = "mobile_request";
    public static final String ALERT_OPEN = "mobile_alert_open";
    public static final String DECIDE = "mobile_decide";
    public static final String RECEIPT = "mobile_receipt";

    /** Méthode vers capacité requise ({@code null} : aucune). */
    public static final Map<String, String> METHODS;

    static {
        LinkedHashMap<String, String> m = new LinkedHashMap<String, String>();
        m.put(HELLO, null);
        m.put(SESSIONS, SESSIONS_READ);
        m.put(SNAPSHOT, THREAD_READ);
        m.put(EVENTS, THREAD_READ);
        m.put(REQUEST, DIFF_READ);
        m.put(ALERT_OPEN, SESSIONS_READ);
        m.put(DECIDE, DECISION_ONCE);
        m.put(RECEIPT, DECISION_ONCE);
        METHODS = Collections.unmodifiableMap(m);
    }

    public static final List<String> WRITES = Collections.singletonList(DECIDE);
    public static final List<String> DECISIONS = Collections.unmodifiableList(Arrays.asList("allow", "deny"));
    public static final List<String> SCOPES = Collections.singletonList("once");
    public static final List<String> REQUEST_STATES =
            Collections.unmodifiableList(Arrays.asList("open", "expired", "resolved"));

    public static final long EVENTS_PER_PAGE = 50;
    public static final long SNAPSHOT_EVENTS = 50;
    public static final long DIFF_LINES = 200;
    public static final long DIFF_BYTES = 16384;

    /** Conduite du client pour un code d'erreur. */
    public enum Handling {
        DEGRADE, PAIR, PURGE, REREAD, SNAPSHOT, RECEIPT;

        public String wire() {
            return name().toLowerCase(java.util.Locale.ROOT);
        }
    }

    public static final Map<String, Handling> ERRORS;

    static {
        LinkedHashMap<String, Handling> e = new LinkedHashMap<String, Handling>();
        e.put("contract_incompatible", Handling.DEGRADE);
        e.put("capability_missing", Handling.DEGRADE);
        e.put("not_paired", Handling.PAIR);
        e.put("revoked", Handling.PURGE);
        e.put("grant_expired", Handling.PAIR);
        e.put("not_found", Handling.REREAD);
        e.put("request_expired", Handling.REREAD);
        e.put("request_resolved", Handling.REREAD);
        e.put("revision_changed", Handling.REREAD);
        e.put("diff_incomplete", Handling.REREAD);
        e.put("cursor_gap", Handling.SNAPSHOT);
        e.put("key_conflict", Handling.REREAD);
        e.put("receipt_unknown", Handling.REREAD);
        e.put("invalid_params", Handling.DEGRADE);
        ERRORS = Collections.unmodifiableMap(e);
    }

    public static final Handling UNKNOWN_ERROR = Handling.RECEIPT;

    private Contract() {
    }

    /** Tout code inconnu se lit comme résultat inconnu : lire le reçu avant toute décision. */
    public static Handling handling(String code) {
        Handling h = ERRORS.get(code);
        return h == null ? UNKNOWN_ERROR : h;
    }

    public static boolean isMethod(String method) {
        return METHODS.containsKey(method);
    }

    public static boolean isCapability(String c) {
        return CAPABILITIES.contains(c);
    }

    /**
     * Vérifie que {@code contract.json} correspond exactement aux types du client.
     *
     * @throws JsonException au premier écart, avec le champ en cause
     */
    public static void verify(String contractJson) throws JsonException {
        Obj c = Obj.parse(contractJson);
        same("contract", VERSION, c.str("contract"));
        Obj env = c.obj("envelope");
        same("envelope.success", Arrays.asList("contract", "ok"), env.strs("success"));
        same("envelope.failure", Arrays.asList("contract", "error"), env.strs("failure"));
        Obj l = c.obj("limits");
        same("limits.eventsPerPage", EVENTS_PER_PAGE, l.num("eventsPerPage"));
        same("limits.snapshotEvents", SNAPSHOT_EVENTS, l.num("snapshotEvents"));
        same("limits.diffLines", DIFF_LINES, l.num("diffLines"));
        same("limits.diffBytes", DIFF_BYTES, l.num("diffBytes"));
        if (l.keys().size() != 4) {
            throw new JsonException("limits : borne inconnue du client");
        }
        same("capabilities", CAPABILITIES, c.strs("capabilities"));
        Obj methods = c.obj("methods");
        same("methods", new ArrayList<String>(METHODS.keySet()), new ArrayList<String>(methods.keys()));
        for (Map.Entry<String, String> e : METHODS.entrySet()) {
            same("methods." + e.getKey(), e.getValue(), methods.optStr(e.getKey()));
        }
        same("writes", WRITES, c.strs("writes"));
        same("decisions", DECISIONS, c.strs("decisions"));
        same("scopes", SCOPES, c.strs("scopes"));
        same("requestStates", REQUEST_STATES, c.strs("requestStates"));
        Obj errors = c.obj("errors");
        same("errors", new ArrayList<String>(ERRORS.keySet()), new ArrayList<String>(errors.keys()));
        for (Map.Entry<String, Handling> e : ERRORS.entrySet()) {
            same("errors." + e.getKey(), e.getValue().wire(), errors.str(e.getKey()));
        }
        same("unknownError", UNKNOWN_ERROR.wire(), c.str("unknownError"));
        same("alert", Arrays.asList("contract", "alert"), c.strs("alert"));
    }

    private static void same(String what, Object expected, Object actual) throws JsonException {
        boolean eq = expected == null ? actual == null : expected.equals(actual);
        if (!eq) {
            throw new JsonException("contrat divergent : " + what);
        }
    }

    private static void same(String what, long expected, long actual) throws JsonException {
        if (expected != actual) {
            throw new JsonException("contrat divergent : " + what);
        }
    }
}
