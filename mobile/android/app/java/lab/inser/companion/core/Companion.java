package lab.inser.companion.core;

import java.util.ArrayList;
import java.util.Arrays;
import java.util.Collections;
import java.util.HashMap;
import java.util.HashSet;
import java.util.LinkedHashMap;
import java.util.List;
import java.util.Map;
import java.util.Set;

import lab.inser.companion.core.Json.JsonException;
import lab.inser.companion.core.Screen.Action;
import lab.inser.companion.core.Screen.Dest;
import lab.inser.companion.core.Screen.Row;
import lab.inser.companion.core.Screen.Row.Kind;
import lab.inser.companion.core.Wire.ActiveRequest;
import lab.inser.companion.core.Wire.Event;
import lab.inser.companion.core.Wire.Hello;
import lab.inser.companion.core.Wire.Page;
import lab.inser.companion.core.Wire.Refusal;
import lab.inser.companion.core.Wire.Reply;
import lab.inser.companion.core.Wire.SessionView;
import lab.inser.companion.core.Wire.Sessions;
import lab.inser.companion.core.Wire.Snapshot;

/**
 * Navigation, reprise et états du compagnon, sans Android. Fil unique : la couche Android appelle
 * toutes les méthodes depuis le thread principal et livre les réponses par {@link #deliver}.
 *
 * <p>Règles tenues ici et vérifiées par {@code CoreTests} :
 * <ul>
 * <li>Démarrage vierge : aucune donnée, aucun appel tant qu'aucun essai n'est lancé à la main.</li>
 * <li>Lecture seule : seules {@link #ALLOWED} partent. Aucun ordre, aucune file différée.</li>
 * <li>Une réponse tardive, d'une autre destination ou d'un autre essai est ignorée.</li>
 * <li>La sélection (compte, appareil, hôte, projet, session) est sauvée sans le fil, puis
 * revalidée auprès de l'hôte avant tout affichage de données.</li>
 * <li>{@code revoked} purge tout ce qui vient de l'hôte. Une copie hors ligne n'est pas effaçable
 * à distance.</li>
 * </ul>
 */
public final class Companion {
    /** Transport asynchrone vers un hôte. La réponse revient par {@link #deliver} ou {@link #fail}. */
    public interface Port {
        void send(Call call);
    }

    /** Sélection persistée (identifiants seulement), effacée à la fin de l'essai ou à la purge. */
    public interface Store {
        void save(Map<String, String> state);

        void clear();
    }

    public interface Listener {
        void onChange();
    }

    public interface Ids {
        String newTrialId();
    }

    public static final class Call {
        public final long id;
        public final String host;
        public final String device;
        public final String account;
        public final String contract;
        public final String method;
        public final String params;

        Call(long id, String host, String device, String account, String method, String params) {
            this.id = id;
            this.host = host;
            this.device = device;
            this.account = account;
            this.contract = Contract.VERSION;
            this.method = method;
            this.params = params;
        }
    }

    /** Méthodes que ce client envoie. Aucune écriture. */
    public static final Set<String> ALLOWED = Collections.unmodifiableSet(new HashSet<String>(
            Arrays.asList(Contract.HELLO, Contract.SESSIONS, Contract.SNAPSHOT, Contract.EVENTS)));

    static final int MAX_PAGES = 20;
    static final int MAX_RESYNC = 2;
    static final String STATE_VERSION = "1";
    /** Codes internes, jamais reçus de l'hôte. */
    static final String UNAVAILABLE = "unavailable";
    static final String HISTORY = "history";

    private enum Kind2 { HELLO, SESSIONS, SNAPSHOT, EVENTS }

    private static final class Pending {
        final Kind2 kind;
        final String host;
        final String trialId;

        Pending(Kind2 kind, String host, String trialId) {
            this.kind = kind;
            this.host = host;
            this.trialId = trialId;
        }
    }

    private static final class HostState {
        Hello hello;
        Refusal error;
        boolean loading;
    }

    private static final class Trial {
        final String id;
        final String device;
        final String account;

        Trial(String id, String device, String account) {
            this.id = id;
            this.device = device;
            this.account = account;
        }
    }

    private final Port port;
    private final Ids ids;
    private final List<DevDouble.Device> devices;
    private final List<String> hostIds;
    private final long nowMs;
    private final boolean available;
    private Store store;
    private Listener listener;

    private Trial trial;
    private Dest dest = Dest.START;
    private String hostId;
    private String projectId;
    private String sessionId;
    private boolean restoring;
    private final Map<String, HostState> hosts = new LinkedHashMap<String, HostState>();
    private Sessions sessions;
    private boolean sessionsLoading;
    private Timeline timeline;
    private boolean threadLoading;
    private int pages;
    private int resyncs;
    private Refusal error;
    private Msg notice;

    private long seq;
    private final Map<Long, Pending> pending = new HashMap<Long, Pending>();
    private final Map<String, Long> latestHello = new HashMap<String, Long>();
    private long latestSessions = -1;
    private long latestThread = -1;
    private final List<String> sent = new ArrayList<String>();

    /**
     * @param devices appareils synthétiques proposés à l'essai
     * @param hostIds hôtes rattachés à l'essai
     * @param nowMs horloge synthétique du jeu ({@code nowMs})
     * @param available {@code false} si le contrat embarqué ne correspond pas au client
     */
    public Companion(Port port, Ids ids, List<DevDouble.Device> devices, List<String> hostIds, long nowMs,
            boolean available) {
        this.port = port;
        this.ids = ids;
        this.devices = new ArrayList<DevDouble.Device>(devices);
        this.hostIds = new ArrayList<String>(hostIds);
        this.nowMs = nowMs;
        this.available = available;
    }

    public void setStore(Store store) {
        this.store = store;
    }

    public void setListener(Listener listener) {
        this.listener = listener;
    }

    /** Journal des appels envoyés ({@code hôte méthode}). */
    public List<String> sent() {
        return Collections.unmodifiableList(sent);
    }

    public int pendingCount() {
        return pending.size();
    }

    public Dest dest() {
        return dest;
    }

    public boolean canGoBack() {
        return dest == Dest.SESSIONS || dest == Dest.THREAD;
    }

    // ---------- actions de l'utilisateur ----------

    /** Action délibérée : seul moyen de charger le double synthétique. */
    public void startTrial(String device) {
        if (!available || trial != null || dest != Dest.START) {
            return;
        }
        DevDouble.Device d = device(device);
        if (d == null) {
            return;
        }
        trial = new Trial(ids.newTrialId(), d.id, d.account);
        dest = Dest.HOSTS;
        clearStatus();
        helloAll();
        persist();
        changed();
    }

    public void endTrial() {
        purgeAll();
        if (store != null) {
            store.clear();
        }
        changed();
    }

    public void act(Action action) {
        if (action == null) {
            return;
        }
        switch (action.type) {
            case START_TRIAL:
                startTrial(action.a);
                break;
            case OPEN_HOST:
                openHost(action.a);
                break;
            case OPEN_SESSION:
                openSession(action.a, action.b);
                break;
            default:
                break;
        }
    }

    public void openHost(String id) {
        if (trial == null || dest != Dest.HOSTS || id == null) {
            return;
        }
        HostState hs = hosts.get(id);
        if (hs == null || hs.hello == null || !hs.hello.can(Contract.SESSIONS_READ)) {
            return;
        }
        hostId = id;
        dest = Dest.SESSIONS;
        clearStatus();
        loadSessions(false);
        persist();
        changed();
    }

    /** Ouvre une session de l'hôte courant. Un double appui ou un clic périmé ne change rien. */
    public void openSession(String host, String session) {
        if (trial == null || restoring || (dest != Dest.SESSIONS && dest != Dest.THREAD) || host == null
                || !host.equals(hostId) || sessions == null) {
            return;
        }
        SessionView view = view(session);
        if (view == null || (dest == Dest.THREAD && session.equals(sessionId))) {
            return;
        }
        projectId = view.projectId;
        sessionId = view.sessionId;
        dest = Dest.THREAD;
        clearStatus();
        loadThread();
        persist();
        changed();
    }

    /** Retour système ou flèche haute. {@code false} : laisser le système fermer l'activité. */
    public boolean back() {
        if (dest == Dest.THREAD) {
            dropThread();
            projectId = null;
            sessionId = null;
            dest = Dest.SESSIONS;
            clearStatus();
            if (sessions == null && !sessionsLoading && helloOk(hostId)) {
                loadSessions(false);
            }
            persist();
            changed();
            return true;
        }
        if (dest == Dest.SESSIONS) {
            dropThread();
            sessions = null;
            sessionsLoading = false;
            latestSessions = -1;
            hostId = null;
            restoring = false;
            dest = Dest.HOSTS;
            clearStatus();
            persist();
            changed();
            return true;
        }
        return false;
    }

    /** Relecture délibérée après une erreur. Uniquement des lectures. */
    public void retry() {
        if (trial == null) {
            return;
        }
        clearStatus();
        if (dest == Dest.HOSTS || !helloOk(hostId)) {
            helloAll();
        } else if (dest == Dest.SESSIONS || sessions == null) {
            loadSessions(true);
        } else {
            loadThread();
        }
        changed();
    }

    /** Retour au premier plan : revalider l'accès et rattraper le fil, sans rien écrire. */
    public void resume() {
        if (trial == null) {
            return;
        }
        helloAll();
        if (!restoring && hostId != null && sessions != null && !sessionsLoading) {
            loadSessions(true);
        }
        if (!restoring && dest == Dest.THREAD) {
            if (timeline == null || timeline.cursor() == null) {
                if (!threadLoading) {
                    loadThread();
                }
            } else if (!threadLoading) {
                threadLoading = true;
                pages = 0;
                sendEvents();
            }
        }
        changed();
    }

    /** Mémoire demandée par le système alors que l'interface est cachée : le fil sera relu. */
    public void trimMemory() {
        if (timeline != null) {
            dropThread();
            changed();
        }
    }

    // ---------- état sauvegardé ----------

    /** Identifiants seulement. Jamais le texte du fil, ni les libellés de l'hôte. */
    public Map<String, String> saveState() {
        Map<String, String> s = new LinkedHashMap<String, String>();
        if (trial == null) {
            return s;
        }
        s.put("v", STATE_VERSION);
        s.put("trial", trial.id);
        s.put("device", trial.device);
        s.put("account", trial.account);
        s.put("dest", dest.name());
        if (hostId != null) {
            s.put("host", hostId);
        }
        if (projectId != null) {
            s.put("project", projectId);
        }
        if (sessionId != null) {
            s.put("session", sessionId);
        }
        return s;
    }

    /**
     * Reprend une sélection sauvée. Un état invalide ou inconnu donne un démarrage vierge. Une
     * sélection valide n'affiche rien tant que l'hôte ne l'a pas revalidée.
     */
    public boolean restore(Map<String, String> s) {
        if (trial != null || s == null || s.isEmpty()) {
            return false;
        }
        Dest d = null;
        try {
            d = Dest.valueOf(String.valueOf(s.get("dest")));
        } catch (IllegalArgumentException e) {
            d = null;
        }
        String t = s.get("trial");
        String dev = s.get("device");
        String acc = s.get("account");
        String h = s.get("host");
        String p = s.get("project");
        String se = s.get("session");
        boolean ok = available && STATE_VERSION.equals(s.get("v")) && d != null && d != Dest.START
                && Obj.isOpaque(t) && t.startsWith("trial-") && device(dev) != null && Obj.isOpaque(acc);
        if (ok && (d == Dest.SESSIONS || d == Dest.THREAD)) {
            ok = Obj.isOpaque(h) && hostIds.contains(h);
        }
        if (ok && d == Dest.THREAD) {
            ok = Obj.isOpaque(p) && Obj.isOpaque(se);
        }
        if (!ok) {
            purgeAll();
            if (store != null) {
                store.clear();
            }
            changed();
            return false;
        }
        trial = new Trial(t, dev, acc);
        dest = d;
        hostId = d == Dest.HOSTS ? null : h;
        projectId = d == Dest.THREAD ? p : null;
        sessionId = d == Dest.THREAD ? se : null;
        restoring = d != Dest.HOSTS;
        clearStatus();
        helloAll();
        persist();
        changed();
        return true;
    }

    // ---------- réponses ----------

    /** Réponse brute d'un appel. Ignorée si elle est tardive ou d'une autre destination. */
    public void deliver(long callId, String raw) {
        Pending p = pending.remove(callId);
        if (p == null || trial == null || !trial.id.equals(p.trialId)) {
            return;
        }
        Reply reply = Reply.decode(raw);
        switch (p.kind) {
            case HELLO:
                onHello(callId, p.host, reply);
                break;
            case SESSIONS:
                onSessions(callId, p.host, reply);
                break;
            case SNAPSHOT:
                onSnapshot(callId, p.host, reply);
                break;
            case EVENTS:
                onEvents(callId, p.host, reply);
                break;
            default:
                break;
        }
        changed();
    }

    /** Transport en échec (hôte injoignable, double indisponible). Rien n'est rejoué seul. */
    public void fail(long callId) {
        Pending p = pending.get(callId);
        if (p == null) {
            return;
        }
        Map<String, Object> err = new LinkedHashMap<String, Object>();
        err.put("code", UNAVAILABLE);
        Map<String, Object> env = new LinkedHashMap<String, Object>();
        env.put("contract", Contract.VERSION);
        env.put("error", err);
        deliver(callId, Json.write(env));
    }

    private void onHello(long id, String host, Reply reply) {
        Long latest = latestHello.get(host);
        if (latest == null || latest.longValue() != id) {
            return;
        }
        HostState hs = hosts.get(host);
        if (hs == null) {
            return;
        }
        hs.loading = false;
        Refusal refusal = reply.error;
        Hello hello = null;
        if (refusal == null) {
            try {
                hello = Hello.from(reply.ok);
                if (!hello.host.id.equals(host) || !hello.device.equals(trial.device)
                        || !hello.account.equals(trial.account)) {
                    refusal = Refusal.of(Wire.UNKNOWN);
                } else if (nowMs >= hello.expiresAtMs) {
                    refusal = Refusal.of("grant_expired");
                }
            } catch (JsonException e) {
                refusal = Refusal.of(Wire.UNKNOWN);
            }
        }
        if (refusal != null) {
            Contract.Handling handling = refusal.handling();
            if (handling == Contract.Handling.RECEIPT || handling == Contract.Handling.REREAD
                    || handling == Contract.Handling.SNAPSHOT) {
                // Hôte injoignable ou réponse illisible : rien n'est validé ni retiré, on le dit.
                if (hs.hello == null) {
                    hs.error = refusal;
                }
                if (host.equals(hostId)) {
                    error = refusal;
                }
                return;
            }
            hs.hello = null;
            hs.error = refusal;
            if (handling == Contract.Handling.PURGE) {
                purgeHost(host);
            }
            if (host.equals(hostId)) {
                leaveHost(refusal);
            }
            return;
        }
        hs.hello = hello;
        hs.error = null;
        if (host.equals(hostId) && restoring && sessions == null && !sessionsLoading) {
            if (!hello.can(Contract.SESSIONS_READ)) {
                leaveHost(new Refusal("capability_missing", Contract.SESSIONS_READ, null, null, null));
                return;
            }
            loadSessions(false);
        }
    }

    private void onSessions(long id, String host, Reply reply) {
        if (id != latestSessions || !host.equals(hostId)) {
            return;
        }
        sessionsLoading = false;
        Refusal refusal = reply.error;
        Sessions list = null;
        if (refusal == null) {
            try {
                list = Sessions.from(reply.ok);
                if (!list.host.id.equals(host)) {
                    refusal = Refusal.of(Wire.UNKNOWN);
                }
            } catch (JsonException e) {
                refusal = Refusal.of(Wire.UNKNOWN);
            }
        }
        if (refusal != null) {
            onRefusal(host, refusal);
            return;
        }
        sessions = list;
        if (dest == Dest.THREAD) {
            SessionView v = view(sessionId);
            if (v == null || !v.projectId.equals(projectId)) {
                // Session disparue ou hors périmètre : rien n'en est montré.
                dropThread();
                projectId = null;
                sessionId = null;
                dest = Dest.SESSIONS;
                restoring = false;
                notice = Msg.RESTORE_LOST;
                persist();
            } else if (timeline == null && !threadLoading) {
                loadThread();
            }
        } else if (dest == Dest.SESSIONS) {
            restoring = false;
        }
    }

    private void onSnapshot(long id, String host, Reply reply) {
        if (id != latestThread || !host.equals(hostId) || timeline == null) {
            return;
        }
        Refusal refusal = reply.error;
        if (refusal == null) {
            try {
                Snapshot s = Snapshot.from(reply.ok);
                if (!s.projectId.equals(projectId)) {
                    refusal = Refusal.of(Wire.UNKNOWN);
                } else {
                    Timeline.Result r = timeline.applySnapshot(s);
                    if (r.outcome == Timeline.Outcome.REPLACED) {
                        restoring = false;
                        pages = 0;
                        sendEvents();
                        return;
                    }
                    if (r.outcome == Timeline.Outcome.NEED_SNAPSHOT) {
                        resync();
                        return;
                    }
                    refusal = Refusal.of(Wire.UNKNOWN);
                }
            } catch (JsonException e) {
                refusal = Refusal.of(Wire.UNKNOWN);
            }
        }
        threadLoading = false;
        onRefusal(host, refusal);
    }

    private void onEvents(long id, String host, Reply reply) {
        if (id != latestThread || !host.equals(hostId) || timeline == null) {
            return;
        }
        Refusal refusal = reply.error;
        if (refusal == null) {
            try {
                Page page = Page.from(reply.ok);
                Timeline.Result r = timeline.applyPage(page);
                if (r.outcome == Timeline.Outcome.APPLIED) {
                    if (page.more && pages < MAX_PAGES) {
                        sendEvents();
                    } else {
                        threadLoading = false;
                    }
                    return;
                }
                if (r.outcome == Timeline.Outcome.NEED_SNAPSHOT) {
                    resync();
                    return;
                }
                refusal = Refusal.of(Wire.UNKNOWN);
            } catch (JsonException e) {
                refusal = Refusal.of(Wire.UNKNOWN);
            }
        }
        if (refusal.handling() == Contract.Handling.SNAPSHOT) {
            resync();
            return;
        }
        threadLoading = false;
        onRefusal(host, refusal);
    }

    private void onRefusal(String host, Refusal refusal) {
        switch (refusal.handling()) {
            case PURGE:
                HostState hs = hosts.get(host);
                if (hs != null) {
                    hs.hello = null;
                    hs.error = refusal;
                }
                purgeHost(host);
                leaveHost(refusal);
                break;
            case PAIR:
                HostState ps = hosts.get(host);
                if (ps != null) {
                    ps.hello = null;
                    ps.error = refusal;
                }
                leaveHost(refusal);
                break;
            case REREAD:
                if (dest == Dest.THREAD) {
                    dropThread();
                    projectId = null;
                    sessionId = null;
                    dest = Dest.SESSIONS;
                    restoring = false;
                    notice = Msg.RESTORE_LOST;
                    loadSessions(false);
                    persist();
                } else {
                    error = refusal;
                }
                break;
            default:
                error = refusal;
                break;
        }
    }

    private void resync() {
        if (resyncs >= MAX_RESYNC) {
            threadLoading = false;
            error = Refusal.of(HISTORY);
            return;
        }
        resyncs++;
        threadLoading = true;
        latestThread = send(Kind2.SNAPSHOT, hostId, Contract.SNAPSHOT, params("sessionId", sessionId));
    }

    // ---------- envois ----------

    private void helloAll() {
        for (String h : hostIds) {
            HostState hs = hosts.get(h);
            if (hs == null) {
                hs = new HostState();
                hosts.put(h, hs);
            }
            hs.loading = true;
            latestHello.put(h, send(Kind2.HELLO, h, Contract.HELLO, "{}"));
        }
    }

    private void loadSessions(boolean keep) {
        if (!keep) {
            sessions = null;
        }
        sessionsLoading = true;
        latestSessions = send(Kind2.SESSIONS, hostId, Contract.SESSIONS, "{}");
    }

    private void loadThread() {
        HostState hs = hosts.get(hostId);
        dropThread();
        if (hs == null || hs.hello == null) {
            return;
        }
        if (!hs.hello.can(Contract.THREAD_READ)) {
            error = new Refusal("capability_missing", Contract.THREAD_READ, null, null, null);
            return;
        }
        timeline = new Timeline(hostId, sessionId);
        threadLoading = true;
        pages = 0;
        resyncs = 0;
        latestThread = send(Kind2.SNAPSHOT, hostId, Contract.SNAPSHOT, params("sessionId", sessionId));
    }

    private void sendEvents() {
        pages++;
        Map<String, Object> m = new LinkedHashMap<String, Object>();
        m.put("sessionId", sessionId);
        m.put("after", timeline.cursor().toJson());
        m.put("limit", Contract.EVENTS_PER_PAGE);
        latestThread = send(Kind2.EVENTS, hostId, Contract.EVENTS, Json.write(m));
    }

    private static String params(String k, String v) {
        Map<String, Object> m = new LinkedHashMap<String, Object>();
        m.put(k, v);
        return Json.write(m);
    }

    private long send(Kind2 kind, String host, String method, String params) {
        if (!ALLOWED.contains(method)) {
            throw new IllegalStateException("méthode non autorisée par ce client : " + method);
        }
        long id = ++seq;
        pending.put(id, new Pending(kind, host, trial.id));
        sent.add(host + " " + method);
        port.send(new Call(id, host, trial.device, trial.account, method, params));
        return id;
    }

    // ---------- purge et sortie ----------

    private void dropThread() {
        timeline = null;
        threadLoading = false;
        latestThread = -1;
    }

    /** Hôte quitté sur refus : aucune donnée de cet hôte ne reste à l'écran. */
    private void leaveHost(Refusal refusal) {
        dropThread();
        sessions = null;
        sessionsLoading = false;
        latestSessions = -1;
        hostId = null;
        projectId = null;
        sessionId = null;
        restoring = false;
        if (dest == Dest.SESSIONS || dest == Dest.THREAD) {
            dest = Dest.HOSTS;
        }
        error = refusal;
        persist();
    }

    /** {@code revoked} : tout ce qui vient de cet hôte est retiré de la mémoire du client. */
    private void purgeHost(String host) {
        HostState hs = hosts.get(host);
        if (hs != null) {
            hs.hello = null;
        }
        if (host.equals(hostId)) {
            dropThread();
            sessions = null;
        }
    }

    private void purgeAll() {
        trial = null;
        dest = Dest.START;
        hostId = null;
        projectId = null;
        sessionId = null;
        restoring = false;
        hosts.clear();
        sessions = null;
        sessionsLoading = false;
        dropThread();
        pending.clear();
        latestHello.clear();
        latestSessions = -1;
        clearStatus();
    }

    private void clearStatus() {
        error = null;
        notice = null;
    }

    private void persist() {
        if (store != null && trial != null) {
            store.save(saveState());
        }
    }

    private void changed() {
        if (listener != null) {
            listener.onChange();
        }
    }

    private DevDouble.Device device(String id) {
        for (DevDouble.Device d : devices) {
            if (d.id.equals(id)) {
                return d;
            }
        }
        return null;
    }

    private SessionView view(String id) {
        if (sessions == null || id == null) {
            return null;
        }
        for (SessionView v : sessions.sessions) {
            if (v.sessionId.equals(id)) {
                return v;
            }
        }
        return null;
    }

    private boolean helloOk(String host) {
        HostState hs = host == null ? null : hosts.get(host);
        return hs != null && hs.hello != null;
    }

    // ---------- écran ----------

    public Screen screen() {
        List<Row> list = new ArrayList<Row>();
        List<Row> detail = new ArrayList<Row>();
        Text title;
        Text subtitle = null;
        Text listTitle = null;
        Text listSubtitle = null;
        boolean busy = false;
        Hello hello = helloOk(hostId) ? hosts.get(hostId).hello : null;
        SessionView current = view(sessionId);
        boolean hostShown = hello != null && !restoring;
        boolean sessionShown = hostShown && current != null && current.projectId.equals(projectId);

        switch (dest) {
            case START:
                title = Text.of(Msg.TITLE_START);
                startRows(list);
                break;
            case HOSTS:
                title = Text.of(Msg.TITLE_HOSTS);
                for (String h : hostIds) {
                    HostState hs = hosts.get(h);
                    list.add(hostRow(h, hs));
                    busy |= hs != null && hs.loading;
                }
                break;
            default:
                if (hello != null && (hostShown || dest == Dest.SESSIONS && sessions != null)) {
                    listTitle = Text.raw(hello.host.label);
                    listSubtitle = Text.of(Msg.HOST_SUBTITLE, hello.host.id, rights(hello));
                    sessionRows(list);
                }
                busy = sessionsLoading || restoring;
                if (dest == Dest.SESSIONS) {
                    title = listTitle == null ? Text.of(Msg.TITLE_RESTORING) : listTitle;
                    subtitle = listSubtitle;
                } else if (sessionShown && timeline != null && timeline.cursor() != null) {
                    title = Text.raw(current.title);
                    subtitle = Text.of(Msg.THREAD_SUBTITLE, hello.host.label, hello.host.id, current.projectLabel);
                    threadRows(detail, hello);
                } else if (sessionShown) {
                    title = Text.raw(current.title);
                    subtitle = Text.of(Msg.THREAD_SUBTITLE, hello.host.label, hello.host.id, current.projectLabel);
                } else {
                    title = Text.of(Msg.TITLE_RESTORING);
                }
                busy |= threadLoading;
                break;
        }

        Text trialText = trial == null ? null
                : Text.of(Msg.TRIAL_BANNER, trial.id, trial.device, trial.account, Contract.VERSION);
        Text status = null;
        boolean isError = false;
        boolean retry = false;
        if (!available) {
            status = Text.of(Msg.ERR_CONTRACT_ASSET);
            isError = true;
        } else if (error != null) {
            status = errorText(error);
            isError = true;
            Contract.Handling h = error.handling();
            retry = h == Contract.Handling.RECEIPT || h == Contract.Handling.REREAD
                    || h == Contract.Handling.SNAPSHOT;
        } else if (notice != null) {
            status = Text.of(notice);
        } else if (busy) {
            status = Text.of(restoring ? Msg.RESTORING : Msg.LOADING);
        }
        return new Screen(dest, title, subtitle, listTitle, listSubtitle, trialText, status, isError, busy, retry,
                canGoBack(), trial != null, list, detail);
    }

    private void startRows(List<Row> list) {
        list.add(new Row("start.unpaired", Kind.INFO, Text.of(Msg.START_UNPAIRED_TITLE),
                Text.of(Msg.START_UNPAIRED_BODY), null, null, false));
        if (!available) {
            return;
        }
        list.add(new Row("start.trial", Kind.SECTION, Text.of(Msg.SECTION_TRIAL),
                Text.of(Msg.TRIAL_BODY, Contract.VERSION), null, null, false));
        for (DevDouble.Device d : devices) {
            Msg m = Msg.TRIAL_OTHER_TITLE;
            if ("dev-phone".equals(d.id)) {
                m = Msg.TRIAL_PHONE_TITLE;
            } else if ("dev-tablet".equals(d.id)) {
                m = Msg.TRIAL_TABLET_TITLE;
            } else if ("dev-lost".equals(d.id)) {
                m = Msg.TRIAL_REVOKED_TITLE;
            } else if ("dev-old".equals(d.id)) {
                m = Msg.TRIAL_EXPIRED_TITLE;
            }
            list.add(new Row("trial." + d.id, Kind.TRIAL, Text.of(m), Text.of(Msg.TRIAL_SUBTITLE, d.id, d.account),
                    null, new Action(Action.Type.START_TRIAL, d.id, null), false));
        }
    }

    private Row hostRow(String h, HostState hs) {
        if (hs == null || (hs.hello == null && hs.error == null)) {
            return new Row("host." + h, Kind.HOST, Text.raw(h), Text.of(Msg.HOST_CHECKING), null, null, false);
        }
        if (hs.hello == null) {
            return new Row("host." + h, Kind.ERROR, Text.raw(h), errorText(hs.error), null, null, false);
        }
        Hello hello = hs.hello;
        Action open = hello.can(Contract.SESSIONS_READ) ? new Action(Action.Type.OPEN_HOST, h, null) : null;
        return new Row("host." + h, Kind.HOST, Text.raw(hello.host.label),
                Text.of(Msg.HOST_SUBTITLE, hello.host.id, rights(hello)), null, open, false);
    }

    private void sessionRows(List<Row> list) {
        if (sessions == null) {
            return;
        }
        if (sessions.sessions.isEmpty()) {
            list.add(new Row("sessions.empty", Kind.INFO, Text.of(Msg.SESSIONS_EMPTY), null, null, null, false));
        }
        for (SessionView v : sessions.sessions) {
            Text badge = v.activeRequests > 0 ? Text.of(Msg.SESSION_REQUESTS, v.activeRequests) : null;
            boolean selected = dest == Dest.THREAD && v.sessionId.equals(sessionId);
            list.add(new Row("session." + v.hostId + "." + v.sessionId, Kind.SESSION, Text.raw(v.title),
                    Text.of(Msg.SESSION_SUBTITLE, v.projectLabel, v.turn, state(v.state)), badge,
                    new Action(Action.Type.OPEN_SESSION, v.hostId, v.sessionId), selected));
        }
    }

    private void threadRows(List<Row> detail, Hello hello) {
        String base = hostId + "." + sessionId;
        if (!timeline.complete()) {
            detail.add(new Row("thread.partial." + base, Kind.INFO, Text.of(Msg.THREAD_PARTIAL), null, null, null,
                    false));
        }
        detail.add(new Row("thread.events." + base, Kind.SECTION, Text.of(Msg.SECTION_EVENTS), null, null, null,
                false));
        if (timeline.events().isEmpty()) {
            detail.add(new Row("thread.empty." + base, Kind.INFO, Text.of(Msg.THREAD_EMPTY), null, null, null, false));
        }
        for (Event e : timeline.events()) {
            detail.add(eventRow(base, e));
        }
        detail.add(new Row("thread.requests." + base, Kind.SECTION, Text.of(Msg.SECTION_REQUESTS), null, null, null,
                false));
        if (timeline.active().isEmpty()) {
            detail.add(new Row("requests.none." + base, Kind.INFO, Text.of(Msg.REQUESTS_NONE), null, null, null,
                    false));
        }
        boolean decide = hello.can(Contract.DECISION_ONCE) && hello.can(Contract.DIFF_READ);
        for (ActiveRequest a : timeline.active()) {
            detail.add(new Row("request." + base + "." + a.requestId, Kind.REQUEST,
                    Text.of(Msg.REQUEST_TITLE, a.requestId, a.revision, a.turn),
                    Text.of(decide ? Msg.REQUEST_LATER : Msg.REQUEST_READ_ONLY), null, null, false));
        }
    }

    private static Row eventRow(String base, Event e) {
        String turn = e.turn == null ? "-" : String.valueOf(e.turn);
        Text meta = Text.of(Msg.EV_META, e.seq, turn);
        Text title;
        Text subtitle = meta;
        if ("turn.started".equals(e.kind)) {
            title = Text.of(Msg.EV_TURN, turn);
        } else if ("message".equals(e.kind) && e.text != null) {
            title = Text.of(Msg.EV_MESSAGE, turn);
            subtitle = Text.raw(e.text);
        } else if ("request.opened".equals(e.kind)) {
            title = Text.of(Msg.EV_REQUEST_OPENED, e.requestId, e.revision);
        } else if ("request.revised".equals(e.kind)) {
            title = Text.of(Msg.EV_REQUEST_REVISED, e.requestId, e.revision);
        } else if ("request.resolved".equals(e.kind)) {
            title = Text.of(Msg.EV_REQUEST_RESOLVED, e.requestId);
        } else if ("request.expired".equals(e.kind)) {
            title = Text.of(Msg.EV_REQUEST_EXPIRED, e.requestId);
        } else {
            title = Text.of(Msg.EV_OTHER, e.kind);
        }
        return new Row("event." + base + "." + e.seq, Kind.EVENT, title, subtitle, null, null, false);
    }

    private static Text rights(Hello h) {
        if (h.can(Contract.DECISION_ONCE)) {
            return Text.of(Msg.RIGHTS_DECIDE);
        }
        if (h.can(Contract.THREAD_READ)) {
            return Text.of(Msg.RIGHTS_READ);
        }
        if (h.can(Contract.SESSIONS_READ)) {
            return Text.of(Msg.RIGHTS_SESSIONS);
        }
        return Text.of(Msg.RIGHTS_NONE);
    }

    private static Text state(String s) {
        if ("waiting".equals(s)) {
            return Text.of(Msg.STATE_WAITING);
        }
        if ("idle".equals(s)) {
            return Text.of(Msg.STATE_IDLE);
        }
        return Text.of(Msg.STATE_OTHER, s);
    }

    static Text errorText(Refusal r) {
        String c = r.code;
        if ("not_paired".equals(c)) {
            return Text.of(Msg.ERR_NOT_PAIRED);
        }
        if ("revoked".equals(c)) {
            return Text.of(Msg.ERR_REVOKED);
        }
        if ("grant_expired".equals(c)) {
            return Text.of(Msg.ERR_GRANT_EXPIRED);
        }
        if ("not_found".equals(c)) {
            return Text.of(Msg.ERR_NOT_FOUND);
        }
        if ("contract_incompatible".equals(c)) {
            return Text.of(Msg.ERR_INCOMPATIBLE);
        }
        if ("capability_missing".equals(c)) {
            return Text.of(Msg.ERR_CAPABILITY, r.capability == null ? "?" : r.capability);
        }
        if ("invalid_params".equals(c)) {
            return Text.of(Msg.ERR_INVALID);
        }
        if (UNAVAILABLE.equals(c)) {
            return Text.of(Msg.ERR_UNAVAILABLE);
        }
        if (HISTORY.equals(c)) {
            return Text.of(Msg.ERR_HISTORY);
        }
        return Text.of(Msg.ERR_UNKNOWN);
    }
}
