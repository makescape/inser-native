package lab.inser.companion.core;

import java.nio.charset.Charset;
import java.util.ArrayList;
import java.util.Collections;
import java.util.LinkedHashMap;
import java.util.List;
import java.util.Map;
import java.util.TreeSet;

import lab.inser.companion.core.Json.JsonException;

/**
 * Double synthétique local de deux hôtes, en <b>lecture seule</b>, construit sur
 * {@code mobile/contract/v1/fixtures.json} (embarqué tel quel dans l'APK). Il reproduit la
 * projection de {@code crates/inser-core/src/harness/mobile/double.rs} pour les méthodes de lecture
 * et refuse de servir une écriture ({@code mobile_decide}) ou un reçu : MOB-04 n'envoie aucun ordre.
 *
 * <p>Les données sources (projets et sessions hors périmètre, textes non accordés) ne sortent
 * jamais d'ici : seule la projection v1 autorisée pour l'appareil est rendue. L'horloge est
 * {@code nowMs} du jeu, jamais l'heure du système.
 */
public final class DevDouble {
    private static final Charset UTF8 = Charset.forName("UTF-8");

    /** Écriture demandée au double de lecture : erreur de programmation, jamais un succès. */
    public static final class WriteRefused extends RuntimeException {
        WriteRefused(String method) {
            super("le double de développement ne sert aucune écriture : " + method);
        }
    }

    private static final class Grant {
        String device;
        String account;
        long grantVersion;
        List<String> projects;
        List<String> capabilities;
        long expiresAtMs;
        boolean revoked;
    }

    private static final class Session {
        String id;
        String project;
        String title;
        String state;
        long turn;
        String epoch;
        long retainedFrom;
        List<Map<String, Object>> events = new ArrayList<Map<String, Object>>();

        long head() {
            if (events.isEmpty()) {
                return Math.max(0, retainedFrom - 1);
            }
            return ((Long) events.get(events.size() - 1).get("seq")).longValue();
        }
    }

    private static final class Request {
        String id;
        String session;
        long turn;
        long revision;
        String effect;
        String summary;
        boolean sensitive;
        long expiresAtMs;
        List<String> diff = new ArrayList<String>();
    }

    private static final class Host {
        String id;
        String label;
        List<String> offered;
        List<Grant> grants = new ArrayList<Grant>();
        Map<String, String[]> alerts = new LinkedHashMap<String, String[]>();
        Map<String, String> projects = new LinkedHashMap<String, String>();
        List<Session> sessions = new ArrayList<Session>();
        List<Request> requests = new ArrayList<Request>();
    }

    /** Un appareil synthétique proposé par l'essai. */
    public static final class Device {
        public final String id;
        public final String account;
        public final String form;

        Device(String id, String account, String form) {
            this.id = id;
            this.account = account;
            this.form = form;
        }
    }

    public final long nowMs;
    private final List<Device> devices = new ArrayList<Device>();
    private final List<Host> hosts = new ArrayList<Host>();
    private final List<String> calls = new ArrayList<String>();

    private DevDouble(long nowMs) {
        this.nowMs = nowMs;
    }

    public static DevDouble load(String fixturesJson) throws JsonException {
        Obj f = Obj.parse(fixturesJson);
        if (!Contract.VERSION.equals(f.str("contract"))) {
            throw new JsonException("jeu d'une autre version");
        }
        DevDouble d = new DevDouble(f.num("nowMs"));
        for (Obj o : f.objs("devices")) {
            d.devices.add(new Device(o.id("id"), o.id("account"), o.str("form")));
        }
        for (Obj o : f.objs("hosts")) {
            Host h = new Host();
            h.id = o.id("id");
            h.label = o.str("label");
            h.offered = o.strs("offered");
            for (Obj g : o.objs("grants")) {
                Grant gr = new Grant();
                gr.device = g.id("device");
                gr.account = g.id("account");
                gr.grantVersion = g.u32("grantVersion");
                gr.projects = g.ids("projects");
                gr.capabilities = g.strs("capabilities");
                gr.expiresAtMs = g.num("expiresAtMs");
                gr.revoked = g.bool("revoked");
                h.grants.add(gr);
            }
            for (Obj a : o.objs("alerts")) {
                h.alerts.put(a.id("id"), new String[] {a.id("device"), a.id("request")});
            }
            for (Obj p : o.objs("projects")) {
                h.projects.put(p.id("id"), p.str("label"));
            }
            for (Obj s : o.objs("sessions")) {
                Session se = new Session();
                se.id = s.id("id");
                se.project = s.id("project");
                se.title = s.str("title");
                se.state = s.str("state");
                se.turn = s.u32("turn");
                Obj j = s.obj("journal");
                se.epoch = j.str("epoch");
                se.retainedFrom = j.u64("retainedFrom");
                for (Obj e : j.objs("events")) {
                    se.events.add(Wire.Event.from(e).toJson());
                }
                h.sessions.add(se);
            }
            for (Obj r : o.objs("requests")) {
                Request rq = new Request();
                rq.id = r.id("id");
                rq.session = r.id("session");
                rq.turn = r.u32("turn");
                rq.revision = r.u32("revision");
                rq.effect = r.str("effect");
                rq.summary = r.str("summary");
                rq.sensitive = r.bool("sensitive");
                rq.expiresAtMs = r.num("expiresAtMs");
                rq.diff.addAll(r.strs("diff"));
                Obj rep = r.optObj("diffRepeat");
                if (rep != null) {
                    String line = rep.str("line");
                    for (long k = rep.u32("times"); k > 0; k--) {
                        rq.diff.add(line);
                    }
                }
                h.requests.add(rq);
            }
            d.hosts.add(h);
        }
        return d;
    }

    public List<Device> devices() {
        return Collections.unmodifiableList(devices);
    }

    /** Hôtes rattachés à l'essai, dans l'ordre du jeu. Seuls les identifiants sortent. */
    public List<String> hostIds() {
        List<String> out = new ArrayList<String>();
        for (Host h : hosts) {
            out.add(h.id);
        }
        return out;
    }

    public String accountOf(String device) {
        for (Device d : devices) {
            if (d.id.equals(device)) {
                return d.account;
            }
        }
        return "";
    }

    /** Journal des méthodes reçues ({@code host method}), pour les tests de non-écriture. */
    public synchronized List<String> calls() {
        return new ArrayList<String>(calls);
    }

    // ---------- appel ----------

    /**
     * Un appel du client. Rend l'enveloppe que verrait l'appareil, encodée en JSON.
     *
     * @throws WriteRefused si l'appel franchit les contrôles d'accès d'une écriture ou d'un reçu
     */
    public String call(String hostId, String device, String account, String contract, String method, String params) {
        synchronized (this) {
            calls.add(hostId + " " + method);
        }
        Map<String, Object> env = new LinkedHashMap<String, Object>();
        env.put("contract", Contract.VERSION);
        try {
            env.put("ok", answer(hostId, device, account, contract, method, params));
        } catch (Refused r) {
            env.put("error", r.body);
        }
        return Json.write(env);
    }

    private static final class Refused extends Exception {
        final Map<String, Object> body;

        Refused(String code) {
            super(code, null, false, false);
            body = new LinkedHashMap<String, Object>();
            body.put("code", code);
        }

        Refused with(String k, Object v) {
            body.put(k, v);
            return this;
        }
    }

    private Object answer(String hostId, String device, String account, String contract, String method,
            String paramsJson) throws Refused {
        if (!Contract.VERSION.equals(contract) || !Contract.isMethod(method)) {
            throw new Refused("contract_incompatible").with("supported",
                    new ArrayList<Object>(Collections.singletonList(Contract.VERSION)));
        }
        Host host = null;
        for (Host h : hosts) {
            if (h.id.equals(hostId)) {
                host = h;
            }
        }
        Grant grant = null;
        if (host != null) {
            for (Grant g : host.grants) {
                if (g.device.equals(device) && g.account.equals(account)) {
                    grant = g;
                }
            }
        }
        if (grant == null) {
            throw new Refused("not_paired");
        }
        if (grant.revoked) {
            throw new Refused("revoked");
        }
        if (nowMs >= grant.expiresAtMs) {
            throw new Refused("grant_expired");
        }
        List<String> caps = new ArrayList<String>();
        for (String c : Contract.CAPABILITIES) {
            if (grant.capabilities.contains(c) && host.offered.contains(c)) {
                caps.add(c);
            }
        }
        String needed = Contract.METHODS.get(method);
        if (needed != null && !caps.contains(needed)) {
            throw new Refused("capability_missing").with("capability", needed);
        }
        Obj params;
        try {
            params = Obj.parse(paramsJson == null ? "{}" : paramsJson);
        } catch (JsonException e) {
            throw new Refused("invalid_params");
        }
        if (Contract.HELLO.equals(method)) {
            Map<String, Object> m = new LinkedHashMap<String, Object>();
            m.put("host", hostRef(host));
            m.put("device", grant.device);
            m.put("account", grant.account);
            m.put("grantVersion", grant.grantVersion);
            m.put("projects", new ArrayList<Object>(new TreeSet<String>(grant.projects)));
            m.put("offered", new ArrayList<Object>(host.offered));
            m.put("capabilities", new ArrayList<Object>(caps));
            m.put("expiresAtMs", grant.expiresAtMs);
            Map<String, Object> l = new LinkedHashMap<String, Object>();
            l.put("eventsPerPage", Contract.EVENTS_PER_PAGE);
            l.put("snapshotEvents", Contract.SNAPSHOT_EVENTS);
            l.put("diffLines", Contract.DIFF_LINES);
            l.put("diffBytes", Contract.DIFF_BYTES);
            m.put("limits", l);
            return m;
        }
        if (Contract.SESSIONS.equals(method)) {
            List<Object> list = new ArrayList<Object>();
            for (Session s : host.sessions) {
                if (grant.projects.contains(s.project)) {
                    Map<String, Object> v = new LinkedHashMap<String, Object>();
                    v.put("hostId", host.id);
                    v.put("projectId", s.project);
                    v.put("projectLabel", label(host, s.project));
                    v.put("sessionId", s.id);
                    v.put("title", s.title);
                    v.put("state", s.state);
                    v.put("turn", s.turn);
                    v.put("activeRequests", (long) active(host, s.id).size());
                    list.add(v);
                }
            }
            Map<String, Object> m = new LinkedHashMap<String, Object>();
            m.put("host", hostRef(host));
            m.put("sessions", list);
            return m;
        }
        if (Contract.SNAPSHOT.equals(method)) {
            Session s = session(host, grant, text(params, "sessionId"));
            int tail = (int) Math.max(0, s.events.size() - Contract.SNAPSHOT_EVENTS);
            Map<String, Object> m = new LinkedHashMap<String, Object>();
            m.put("host", hostRef(host));
            m.put("projectId", s.project);
            m.put("sessionId", s.id);
            m.put("cursor", cursor(s.epoch, s.head()));
            m.put("complete", s.retainedFrom <= 1 && tail == 0);
            m.put("events", new ArrayList<Object>(s.events.subList(tail, s.events.size())));
            m.put("activeRequests", active(host, s.id));
            return m;
        }
        if (Contract.EVENTS.equals(method)) {
            Obj after;
            long limit;
            String epoch;
            long seq;
            try {
                after = params.obj("after");
                epoch = after.str("epoch");
                seq = after.u64("seq");
                limit = params.u64("limit");
            } catch (JsonException e) {
                throw new Refused("invalid_params");
            }
            Session s = session(host, grant, text(params, "sessionId"));
            if (!epoch.equals(s.epoch) || seq > s.head() || seq + 1 < s.retainedFrom) {
                throw new Refused("cursor_gap");
            }
            long bounded = Math.max(1, Math.min(limit, Contract.EVENTS_PER_PAGE));
            List<Object> page = new ArrayList<Object>();
            boolean more = false;
            long last = seq;
            for (Map<String, Object> e : s.events) {
                long es = ((Long) e.get("seq")).longValue();
                if (es <= seq) {
                    continue;
                }
                if (page.size() == bounded) {
                    more = true;
                    break;
                }
                page.add(e);
                last = es;
            }
            Map<String, Object> m = new LinkedHashMap<String, Object>();
            m.put("host", hostRef(host));
            m.put("sessionId", s.id);
            m.put("after", cursor(epoch, seq));
            m.put("limit", bounded);
            m.put("more", more);
            m.put("events", page);
            m.put("next", cursor(s.epoch, last));
            return m;
        }
        if (Contract.REQUEST.equals(method)) {
            Request r = request(host, grant, text(params, "requestId"));
            Session s = session(host, grant, r.session);
            Map<String, Object> v = new LinkedHashMap<String, Object>();
            v.put("hostId", host.id);
            v.put("projectId", s.project);
            v.put("sessionId", s.id);
            v.put("turn", r.turn);
            v.put("requestId", r.id);
            v.put("revision", r.revision);
            v.put("effect", r.effect);
            v.put("summary", r.summary);
            v.put("sensitive", r.sensitive);
            v.put("state", nowMs >= r.expiresAtMs ? "expired" : "open");
            v.put("expiresAtMs", r.expiresAtMs);
            v.put("diff", boundDiff(r.diff));
            Map<String, Object> m = new LinkedHashMap<String, Object>();
            m.put("request", v);
            return m;
        }
        if (Contract.ALERT_OPEN.equals(method)) {
            String id = text(params, "alert");
            String[] alert = host.alerts.get(id);
            if (alert == null || !alert[0].equals(device)) {
                throw new Refused("not_found");
            }
            Request r = request(host, grant, alert[1]);
            Session s = session(host, grant, r.session);
            Map<String, Object> m = new LinkedHashMap<String, Object>();
            m.put("hostId", host.id);
            m.put("sessionId", s.id);
            m.put("requestId", r.id);
            return m;
        }
        // mobile_decide et mobile_receipt, après les mêmes contrôles d'accès que l'hôte.
        throw new WriteRefused(method);
    }

    private static Map<String, Object> hostRef(Host h) {
        Map<String, Object> m = new LinkedHashMap<String, Object>();
        m.put("id", h.id);
        m.put("label", h.label);
        return m;
    }

    private static Map<String, Object> cursor(String epoch, long seq) {
        Map<String, Object> m = new LinkedHashMap<String, Object>();
        m.put("epoch", epoch);
        m.put("seq", seq);
        return m;
    }

    private static String label(Host h, String project) {
        String l = h.projects.get(project);
        return l == null ? "" : l;
    }

    private static String text(Obj params, String k) throws Refused {
        try {
            return params.str(k);
        } catch (JsonException e) {
            throw new Refused("invalid_params");
        }
    }

    /** Hors périmètre et inexistant donnent la même réponse : l'existence n'est pas révélée. */
    private static Session session(Host h, Grant g, String id) throws Refused {
        for (Session s : h.sessions) {
            if (s.id.equals(id) && g.projects.contains(s.project)) {
                return s;
            }
        }
        throw new Refused("not_found");
    }

    private static Request request(Host h, Grant g, String id) throws Refused {
        for (Request r : h.requests) {
            if (r.id.equals(id)) {
                return r;
            }
        }
        throw new Refused("not_found");
    }

    private List<Object> active(Host h, String session) {
        List<Object> out = new ArrayList<Object>();
        for (Request r : h.requests) {
            if (r.session.equals(session) && nowMs < r.expiresAtMs) {
                Map<String, Object> a = new LinkedHashMap<String, Object>();
                a.put("requestId", r.id);
                a.put("revision", r.revision);
                a.put("turn", r.turn);
                out.add(a);
            }
        }
        return out;
    }

    /** Aperçu borné en lignes et en octets UTF-8, coupé sur une frontière de caractère. */
    static Map<String, Object> boundDiff(List<String> lines) {
        long budget = Contract.DIFF_BYTES;
        List<Object> kept = new ArrayList<Object>();
        boolean truncated = false;
        for (String line : lines) {
            if (kept.size() == Contract.DIFF_LINES || budget == 0) {
                truncated = true;
                break;
            }
            byte[] bytes = line.getBytes(UTF8);
            if (bytes.length <= budget) {
                budget -= bytes.length;
                kept.add(line);
            } else {
                StringBuilder b = new StringBuilder();
                int used = 0;
                for (int k = 0; k < line.length();) {
                    int cp = line.codePointAt(k);
                    int n = new String(Character.toChars(cp)).getBytes(UTF8).length;
                    if (used + n > budget) {
                        break;
                    }
                    used += n;
                    b.appendCodePoint(cp);
                    k += Character.charCount(cp);
                }
                kept.add(b.toString());
                truncated = true;
                break;
            }
        }
        Map<String, Object> m = new LinkedHashMap<String, Object>();
        m.put("lines", kept);
        m.put("totalLines", (long) lines.size());
        m.put("truncated", truncated);
        return m;
    }
}
