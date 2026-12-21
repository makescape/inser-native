package lab.inser.companion.core;

import java.util.ArrayList;
import java.util.Collections;
import java.util.LinkedHashMap;
import java.util.List;
import java.util.Map;

import lab.inser.companion.core.Json.JsonException;

/**
 * Enveloppe et vues projetées de {@code inser.mobile/1}, décodées strictement puis réencodables
 * (procédure de {@code mobile/contract/README.md}, étape 3).
 */
public final class Wire {
    private Wire() {
    }

    /** Code interne d'un résultat illisible ou ambigu. Conduite : {@code receipt}. */
    public static final String UNKNOWN = "unknown";

    // ---------- enveloppe ----------

    public static final class Refusal {
        public final String code;
        public final String capability;
        public final Long revision;
        public final List<String> supported;
        public final Resolution resolution;

        public Refusal(String code, String capability, Long revision, List<String> supported, Resolution resolution) {
            this.code = code;
            this.capability = capability;
            this.revision = revision;
            this.supported = supported;
            this.resolution = resolution;
        }

        public static Refusal of(String code) {
            return new Refusal(code, null, null, null, null);
        }

        public Contract.Handling handling() {
            return Contract.handling(code);
        }

        static Refusal from(Obj o) throws JsonException {
            String code = o.str("code");
            if (code.isEmpty()) {
                throw new JsonException("code vide");
            }
            String cap = o.optStr("capability");
            Obj res = o.optObj("resolution");
            return new Refusal(code, cap, o.optU32("revision"), o.has("supported") ? o.strs("supported") : null,
                    res == null ? null : Resolution.from(res));
        }

        public Map<String, Object> toJson() {
            Map<String, Object> m = new LinkedHashMap<String, Object>();
            m.put("code", code);
            if (capability != null) {
                m.put("capability", capability);
            }
            if (revision != null) {
                m.put("revision", revision);
            }
            if (supported != null) {
                m.put("supported", new ArrayList<Object>(supported));
            }
            if (resolution != null) {
                m.put("resolution", resolution.toJson());
            }
            return m;
        }
    }

    /** Une réponse : soit {@code ok}, soit {@code error}. Jamais les deux. */
    public static final class Reply {
        public final Obj ok;
        public final Refusal error;

        private Reply(Obj ok, Refusal error) {
            this.ok = ok;
            this.error = error;
        }

        public boolean isOk() {
            return ok != null;
        }

        /**
         * Lit une enveloppe sans jamais lever. Une autre version est incompatible, une enveloppe
         * ambiguë ou illisible est un résultat inconnu, jamais un succès.
         */
        public static Reply decode(String raw) {
            Obj env;
            try {
                env = Obj.parse(raw);
            } catch (JsonException e) {
                return new Reply(null, Refusal.of(UNKNOWN));
            }
            Object contract = env.raw().get("contract");
            if (!Contract.VERSION.equals(contract)) {
                return new Reply(null, Refusal.of("contract_incompatible"));
            }
            boolean ok = env.raw().containsKey("ok");
            boolean error = env.raw().containsKey("error");
            if (ok == error) {
                return new Reply(null, Refusal.of(UNKNOWN));
            }
            try {
                if (error) {
                    return new Reply(null, Refusal.from(env.obj("error")));
                }
                return new Reply(env.obj("ok"), null);
            } catch (JsonException e) {
                return new Reply(null, Refusal.of(UNKNOWN));
            }
        }
    }

    // ---------- identités ----------

    public static final class HostRef {
        public final String id;
        public final String label;

        public HostRef(String id, String label) {
            this.id = id;
            this.label = label;
        }

        static HostRef from(Obj o) throws JsonException {
            return new HostRef(o.id("id"), o.str("label"));
        }

        public Map<String, Object> toJson() {
            Map<String, Object> m = new LinkedHashMap<String, Object>();
            m.put("id", id);
            m.put("label", label);
            return m;
        }
    }

    public static final class Cursor {
        public final String epoch;
        public final long seq;

        public Cursor(String epoch, long seq) {
            this.epoch = epoch;
            this.seq = seq;
        }

        static Cursor from(Obj o) throws JsonException {
            return new Cursor(o.str("epoch"), o.u64("seq"));
        }

        public Map<String, Object> toJson() {
            Map<String, Object> m = new LinkedHashMap<String, Object>();
            m.put("epoch", epoch);
            m.put("seq", seq);
            return m;
        }

        @Override
        public boolean equals(Object o) {
            return o instanceof Cursor && ((Cursor) o).seq == seq && ((Cursor) o).epoch.equals(epoch);
        }

        @Override
        public int hashCode() {
            return epoch.hashCode() * 31 + (int) seq;
        }
    }

    public static final class Event {
        public final long seq;
        public final String kind;
        public final Long turn;
        public final String requestId;
        public final Long revision;
        public final String text;

        public Event(long seq, String kind, Long turn, String requestId, Long revision, String text) {
            this.seq = seq;
            this.kind = kind;
            this.turn = turn;
            this.requestId = requestId;
            this.revision = revision;
            this.text = text;
        }

        static Event from(Obj o) throws JsonException {
            String kind = o.str("kind");
            if (kind.isEmpty()) {
                throw new JsonException("kind vide");
            }
            return new Event(o.u64("seq"), kind, o.optU32("turn"), o.optId("requestId"), o.optU32("revision"),
                    o.optStr("text"));
        }

        public Map<String, Object> toJson() {
            Map<String, Object> m = new LinkedHashMap<String, Object>();
            m.put("seq", seq);
            m.put("kind", kind);
            if (turn != null) {
                m.put("turn", turn);
            }
            if (requestId != null) {
                m.put("requestId", requestId);
            }
            if (revision != null) {
                m.put("revision", revision);
            }
            if (text != null) {
                m.put("text", text);
            }
            return m;
        }

        @Override
        public boolean equals(Object o) {
            if (!(o instanceof Event)) {
                return false;
            }
            Event e = (Event) o;
            return seq == e.seq && kind.equals(e.kind) && eq(turn, e.turn) && eq(requestId, e.requestId)
                    && eq(revision, e.revision) && eq(text, e.text);
        }

        @Override
        public int hashCode() {
            return (int) seq * 31 + kind.hashCode();
        }
    }

    static boolean eq(Object a, Object b) {
        return a == null ? b == null : a.equals(b);
    }

    public static final class ActiveRequest {
        public final String requestId;
        public final long revision;
        public final long turn;

        public ActiveRequest(String requestId, long revision, long turn) {
            this.requestId = requestId;
            this.revision = revision;
            this.turn = turn;
        }

        static ActiveRequest from(Obj o) throws JsonException {
            return new ActiveRequest(o.id("requestId"), o.u32("revision"), o.u32("turn"));
        }

        public Map<String, Object> toJson() {
            Map<String, Object> m = new LinkedHashMap<String, Object>();
            m.put("requestId", requestId);
            m.put("revision", revision);
            m.put("turn", turn);
            return m;
        }
    }

    // ---------- vues ----------

    public static final class Hello {
        public final HostRef host;
        public final String device;
        public final String account;
        public final long grantVersion;
        public final List<String> projects;
        public final List<String> offered;
        public final List<String> capabilities;
        public final long expiresAtMs;
        public final Map<String, Object> limits;

        Hello(HostRef host, String device, String account, long grantVersion, List<String> projects,
                List<String> offered, List<String> capabilities, long expiresAtMs, Map<String, Object> limits) {
            this.host = host;
            this.device = device;
            this.account = account;
            this.grantVersion = grantVersion;
            this.projects = projects;
            this.offered = offered;
            this.capabilities = capabilities;
            this.expiresAtMs = expiresAtMs;
            this.limits = limits;
        }

        public static Hello from(Obj o) throws JsonException {
            Obj l = o.obj("limits");
            Map<String, Object> limits = new LinkedHashMap<String, Object>();
            for (String k : new String[] {"eventsPerPage", "snapshotEvents", "diffLines", "diffBytes"}) {
                limits.put(k, l.u32(k));
            }
            return new Hello(HostRef.from(o.obj("host")), o.id("device"), o.id("account"), o.u32("grantVersion"),
                    o.ids("projects"), o.strs("offered"), o.strs("capabilities"), o.num("expiresAtMs"), limits);
        }

        /** Capacités effectives : accordées et offertes, connues du client. Une inconnue est ignorée. */
        public List<String> effective() {
            List<String> out = new ArrayList<String>();
            for (String c : Contract.CAPABILITIES) {
                if (capabilities.contains(c) && offered.contains(c)) {
                    out.add(c);
                }
            }
            return Collections.unmodifiableList(out);
        }

        public boolean can(String capability) {
            return effective().contains(capability);
        }

        public Map<String, Object> toJson() {
            Map<String, Object> m = new LinkedHashMap<String, Object>();
            m.put("host", host.toJson());
            m.put("device", device);
            m.put("account", account);
            m.put("grantVersion", grantVersion);
            m.put("projects", new ArrayList<Object>(projects));
            m.put("offered", new ArrayList<Object>(offered));
            m.put("capabilities", new ArrayList<Object>(capabilities));
            m.put("expiresAtMs", expiresAtMs);
            m.put("limits", limits);
            return m;
        }
    }

    public static final class SessionView {
        public final String hostId;
        public final String projectId;
        public final String projectLabel;
        public final String sessionId;
        public final String title;
        public final String state;
        public final long turn;
        public final long activeRequests;

        SessionView(String hostId, String projectId, String projectLabel, String sessionId, String title, String state,
                long turn, long activeRequests) {
            this.hostId = hostId;
            this.projectId = projectId;
            this.projectLabel = projectLabel;
            this.sessionId = sessionId;
            this.title = title;
            this.state = state;
            this.turn = turn;
            this.activeRequests = activeRequests;
        }

        static SessionView from(Obj o) throws JsonException {
            return new SessionView(o.id("hostId"), o.id("projectId"), o.str("projectLabel"), o.id("sessionId"),
                    o.str("title"), o.str("state"), o.u32("turn"), o.u32("activeRequests"));
        }

        public Map<String, Object> toJson() {
            Map<String, Object> m = new LinkedHashMap<String, Object>();
            m.put("hostId", hostId);
            m.put("projectId", projectId);
            m.put("projectLabel", projectLabel);
            m.put("sessionId", sessionId);
            m.put("title", title);
            m.put("state", state);
            m.put("turn", turn);
            m.put("activeRequests", activeRequests);
            return m;
        }
    }

    public static final class Sessions {
        public final HostRef host;
        public final List<SessionView> sessions;

        Sessions(HostRef host, List<SessionView> sessions) {
            this.host = host;
            this.sessions = sessions;
        }

        /** Chaque session doit appartenir à l'hôte de l'enveloppe, sans doublon. */
        public static Sessions from(Obj o) throws JsonException {
            HostRef host = HostRef.from(o.obj("host"));
            List<SessionView> list = new ArrayList<SessionView>();
            java.util.Set<String> seen = new java.util.HashSet<String>();
            for (Obj s : o.objs("sessions")) {
                SessionView v = SessionView.from(s);
                if (!v.hostId.equals(host.id) || !seen.add(v.sessionId)) {
                    throw new JsonException("session d'un autre hôte ou répétée");
                }
                list.add(v);
            }
            return new Sessions(host, Collections.unmodifiableList(list));
        }

        public Map<String, Object> toJson() {
            Map<String, Object> m = new LinkedHashMap<String, Object>();
            m.put("host", host.toJson());
            List<Object> l = new ArrayList<Object>();
            for (SessionView s : sessions) {
                l.add(s.toJson());
            }
            m.put("sessions", l);
            return m;
        }
    }

    public static final class Snapshot {
        public final HostRef host;
        public final String projectId;
        public final String sessionId;
        public final Cursor cursor;
        public final boolean complete;
        public final List<Event> events;
        public final List<ActiveRequest> activeRequests;

        public Snapshot(HostRef host, String projectId, String sessionId, Cursor cursor, boolean complete,
                List<Event> events, List<ActiveRequest> activeRequests) {
            this.host = host;
            this.projectId = projectId;
            this.sessionId = sessionId;
            this.cursor = cursor;
            this.complete = complete;
            this.events = events;
            this.activeRequests = activeRequests;
        }

        public static Snapshot from(Obj o) throws JsonException {
            List<Event> events = new ArrayList<Event>();
            for (Obj e : o.objs("events")) {
                events.add(Event.from(e));
            }
            List<ActiveRequest> active = new ArrayList<ActiveRequest>();
            for (Obj a : o.objs("activeRequests")) {
                active.add(ActiveRequest.from(a));
            }
            return new Snapshot(HostRef.from(o.obj("host")), o.id("projectId"), o.id("sessionId"),
                    Cursor.from(o.obj("cursor")), o.bool("complete"), Collections.unmodifiableList(events),
                    Collections.unmodifiableList(active));
        }

        public Map<String, Object> toJson() {
            Map<String, Object> m = new LinkedHashMap<String, Object>();
            m.put("host", host.toJson());
            m.put("projectId", projectId);
            m.put("sessionId", sessionId);
            m.put("cursor", cursor.toJson());
            m.put("complete", complete);
            m.put("events", events(events));
            List<Object> a = new ArrayList<Object>();
            for (ActiveRequest r : activeRequests) {
                a.add(r.toJson());
            }
            m.put("activeRequests", a);
            return m;
        }
    }

    static List<Object> events(List<Event> events) {
        List<Object> l = new ArrayList<Object>();
        for (Event e : events) {
            l.add(e.toJson());
        }
        return l;
    }

    public static final class Page {
        public final HostRef host;
        public final String sessionId;
        public final Cursor after;
        public final long limit;
        public final List<Event> events;
        public final Cursor next;
        public final boolean more;

        public Page(HostRef host, String sessionId, Cursor after, long limit, List<Event> events, Cursor next,
                boolean more) {
            this.host = host;
            this.sessionId = sessionId;
            this.after = after;
            this.limit = limit;
            this.events = events;
            this.next = next;
            this.more = more;
        }

        public static Page from(Obj o) throws JsonException {
            List<Event> events = new ArrayList<Event>();
            for (Obj e : o.objs("events")) {
                events.add(Event.from(e));
            }
            return new Page(HostRef.from(o.obj("host")), o.id("sessionId"), Cursor.from(o.obj("after")),
                    o.u32("limit"), Collections.unmodifiableList(events), Cursor.from(o.obj("next")), o.bool("more"));
        }

        public Map<String, Object> toJson() {
            Map<String, Object> m = new LinkedHashMap<String, Object>();
            m.put("host", host.toJson());
            m.put("sessionId", sessionId);
            m.put("after", after.toJson());
            m.put("limit", limit);
            m.put("events", events(events));
            m.put("next", next.toJson());
            m.put("more", more);
            return m;
        }
    }

    public static final class Resolution {
        public final String decision;
        public final long revision;
        public final long atMs;
        public final String by;

        Resolution(String decision, long revision, long atMs, String by) {
            this.decision = decision;
            this.revision = revision;
            this.atMs = atMs;
            this.by = by;
        }

        static Resolution from(Obj o) throws JsonException {
            String decision = o.str("decision");
            String by = o.str("by");
            if (!Contract.DECISIONS.contains(decision) || !("host".equals(by) || "device".equals(by))) {
                throw new JsonException("résolution hors contrat");
            }
            return new Resolution(decision, o.u32("revision"), o.num("atMs"), by);
        }

        public Map<String, Object> toJson() {
            Map<String, Object> m = new LinkedHashMap<String, Object>();
            m.put("decision", decision);
            m.put("revision", revision);
            m.put("atMs", atMs);
            m.put("by", by);
            return m;
        }
    }

    /** Vue de demande, préparée pour MOB-07 : décodée et vérifiée, jamais suivie d'une écriture ici. */
    public static final class RequestView {
        public final String hostId;
        public final String projectId;
        public final String sessionId;
        public final long turn;
        public final String requestId;
        public final long revision;
        public final String effect;
        public final String summary;
        public final boolean sensitive;
        public final String state;
        public final long expiresAtMs;
        public final List<String> diffLines;
        public final long diffTotalLines;
        public final boolean diffTruncated;
        public final Resolution resolution;

        RequestView(Obj o) throws JsonException {
            hostId = o.id("hostId");
            projectId = o.id("projectId");
            sessionId = o.id("sessionId");
            turn = o.u32("turn");
            requestId = o.id("requestId");
            revision = o.u32("revision");
            effect = o.str("effect");
            summary = o.str("summary");
            sensitive = o.bool("sensitive");
            state = o.str("state");
            if (!Contract.REQUEST_STATES.contains(state)) {
                throw new JsonException("état de demande hors contrat");
            }
            expiresAtMs = o.num("expiresAtMs");
            Obj diff = o.obj("diff");
            diffLines = diff.strs("lines");
            diffTotalLines = diff.u32("totalLines");
            diffTruncated = diff.bool("truncated");
            Obj res = o.optObj("resolution");
            resolution = res == null ? null : Resolution.from(res);
        }

        public static RequestView from(Obj reply) throws JsonException {
            return new RequestView(reply.obj("request"));
        }

        public Map<String, Object> toJson() {
            Map<String, Object> r = new LinkedHashMap<String, Object>();
            r.put("hostId", hostId);
            r.put("projectId", projectId);
            r.put("sessionId", sessionId);
            r.put("turn", turn);
            r.put("requestId", requestId);
            r.put("revision", revision);
            r.put("effect", effect);
            r.put("summary", summary);
            r.put("sensitive", sensitive);
            r.put("state", state);
            r.put("expiresAtMs", expiresAtMs);
            Map<String, Object> d = new LinkedHashMap<String, Object>();
            d.put("lines", new ArrayList<Object>(diffLines));
            d.put("totalLines", diffTotalLines);
            d.put("truncated", diffTruncated);
            r.put("diff", d);
            if (resolution != null) {
                r.put("resolution", resolution.toJson());
            }
            Map<String, Object> m = new LinkedHashMap<String, Object>();
            m.put("request", r);
            return m;
        }
    }

    /** Cible d'une alerte (MOB-08) : de quoi relire, sans contenu ni action. */
    public static final class AlertRef {
        public final String hostId;
        public final String sessionId;
        public final String requestId;

        AlertRef(String hostId, String sessionId, String requestId) {
            this.hostId = hostId;
            this.sessionId = sessionId;
            this.requestId = requestId;
        }

        public static AlertRef from(Obj o) throws JsonException {
            return new AlertRef(o.id("hostId"), o.id("sessionId"), o.id("requestId"));
        }

        public Map<String, Object> toJson() {
            Map<String, Object> m = new LinkedHashMap<String, Object>();
            m.put("hostId", hostId);
            m.put("sessionId", sessionId);
            m.put("requestId", requestId);
            return m;
        }
    }

    /**
     * Charge utile d'une notification : exactement {@code { contract, alert }}. Tout autre champ
     * fait rejeter l'alerte. Préparé pour MOB-08, non branché à une notification ici.
     *
     * @return l'identifiant opaque d'alerte
     */
    public static String alertPayload(String raw) throws JsonException {
        Obj o = Obj.parse(raw);
        if (o.keys().size() != 2 || !Contract.VERSION.equals(o.raw().get("contract"))) {
            throw new JsonException("alerte hors contrat");
        }
        return o.id("alert");
    }
}
