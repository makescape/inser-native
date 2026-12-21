package lab.inser.companion.core;

import java.util.ArrayList;
import java.util.Collections;
import java.util.HashSet;
import java.util.List;
import java.util.Set;

import lab.inser.companion.core.Wire.ActiveRequest;
import lab.inser.companion.core.Wire.Cursor;
import lab.inser.companion.core.Wire.Event;
import lab.inser.companion.core.Wire.HostRef;
import lab.inser.companion.core.Wire.Page;
import lab.inser.companion.core.Wire.Snapshot;

/**
 * Le fil suivi par le client : un seul {@code (hostId, sessionId)}, un curseur. Mêmes règles que
 * {@code Timeline} de {@code crates/inser-core/src/harness/mobile.rs}, rejouées sur
 * {@code timeline.json}. Le fil vit en mémoire seulement : il n'est jamais écrit sur disque.
 */
public final class Timeline {
    public enum Outcome { REPLACED, APPLIED, NEED_SNAPSHOT, OTHER_SOURCE }

    public static final class Result {
        public final Outcome outcome;
        public final int added;
        public final int duplicates;

        Result(Outcome outcome, int added, int duplicates) {
            this.outcome = outcome;
            this.added = added;
            this.duplicates = duplicates;
        }

        static final Result REPLACED = new Result(Outcome.REPLACED, 0, 0);
        static final Result NEED_SNAPSHOT = new Result(Outcome.NEED_SNAPSHOT, 0, 0);
        static final Result OTHER_SOURCE = new Result(Outcome.OTHER_SOURCE, 0, 0);
    }

    public final String hostId;
    public final String sessionId;
    private Cursor cursor;
    private boolean complete;
    private String projectId;
    private final List<Event> events = new ArrayList<Event>();
    private final List<ActiveRequest> active = new ArrayList<ActiveRequest>();

    public Timeline(String hostId, String sessionId) {
        this.hostId = hostId;
        this.sessionId = sessionId;
    }

    public Cursor cursor() {
        return cursor;
    }

    public boolean complete() {
        return complete;
    }

    public String projectId() {
        return projectId;
    }

    public List<Event> events() {
        return Collections.unmodifiableList(events);
    }

    public List<ActiveRequest> active() {
        return Collections.unmodifiableList(active);
    }

    private boolean ours(HostRef host, String session) {
        return host.id.equals(hostId) && session.equals(sessionId);
    }

    public Result applySnapshot(Snapshot s) {
        if (!ours(s.host, s.sessionId)) {
            return Result.OTHER_SOURCE;
        }
        Cursor c = s.cursor;
        boolean bad = c.epoch.isEmpty()
                || (cursor != null && cursor.epoch.equals(c.epoch) && c.seq < cursor.seq)
                || s.events.size() > Contract.SNAPSHOT_EVENTS
                || (!s.events.isEmpty() && s.events.get(s.events.size() - 1).seq != c.seq);
        for (int k = 1; !bad && k < s.events.size(); k++) {
            if (s.events.get(k - 1).seq + 1 != s.events.get(k).seq) {
                bad = true;
            }
        }
        Set<String> ids = new HashSet<String>();
        for (ActiveRequest r : s.activeRequests) {
            if (bad || r.requestId.isEmpty() || r.revision == 0 || !ids.add(r.requestId)) {
                bad = true;
            }
        }
        if (bad) {
            return Result.NEED_SNAPSHOT;
        }
        cursor = c;
        complete = s.complete;
        projectId = s.projectId;
        events.clear();
        events.addAll(s.events);
        active.clear();
        active.addAll(s.activeRequests);
        return Result.REPLACED;
    }

    /** Déduplique par {@code seq} et refuse tout trou avant de modifier quoi que ce soit. */
    public Result applyPage(Page p) {
        if (!ours(p.host, p.sessionId)) {
            return Result.OTHER_SOURCE;
        }
        if (cursor == null) {
            return Result.NEED_SNAPSHOT;
        }
        if (!p.after.epoch.equals(cursor.epoch) || !p.next.epoch.equals(cursor.epoch) || p.after.seq > cursor.seq) {
            return Result.NEED_SNAPSHOT;
        }
        long last = p.events.isEmpty() ? p.after.seq : p.events.get(p.events.size() - 1).seq;
        if (p.limit < 1 || p.limit > Contract.EVENTS_PER_PAGE || p.events.size() > p.limit || p.next.seq != last
                || (p.events.isEmpty() && p.more)) {
            return Result.NEED_SNAPSHOT;
        }
        long head = cursor.seq;
        long expected = p.after.seq;
        List<Event> fresh = new ArrayList<Event>();
        int duplicates = 0;
        for (Event e : p.events) {
            boolean request = "request.opened".equals(e.kind) || "request.revised".equals(e.kind);
            if (expected + 1 != e.seq || (request && (e.revision == null || e.revision.longValue() == 0
                    || e.turn == null || e.requestId == null || e.requestId.isEmpty()))) {
                return Result.NEED_SNAPSHOT;
            }
            expected = e.seq;
            if (e.seq <= head) {
                Event known = find(e.seq);
                if (known != null && !known.equals(e)) {
                    return Result.NEED_SNAPSHOT;
                }
                duplicates++;
            } else if (e.seq == head + 1) {
                head = e.seq;
                fresh.add(e);
            } else {
                return Result.NEED_SNAPSHOT;
            }
        }
        for (Event e : fresh) {
            fold(e);
        }
        events.addAll(fresh);
        cursor = new Cursor(cursor.epoch, head);
        return new Result(Outcome.APPLIED, fresh.size(), duplicates);
    }

    private Event find(long seq) {
        for (Event e : events) {
            if (e.seq == seq) {
                return e;
            }
        }
        return null;
    }

    private void fold(Event e) {
        if (e.requestId == null) {
            return;
        }
        int at = -1;
        for (int k = 0; k < active.size(); k++) {
            if (active.get(k).requestId.equals(e.requestId)) {
                at = k;
                break;
            }
        }
        if ("request.opened".equals(e.kind) || "request.revised".equals(e.kind)) {
            if (at >= 0) {
                ActiveRequest a = active.get(at);
                long rev = e.revision == null ? a.revision : e.revision.longValue();
                active.set(at, new ActiveRequest(a.requestId, rev, a.turn));
            } else {
                active.add(new ActiveRequest(e.requestId, e.revision == null ? 1 : e.revision.longValue(),
                        e.turn == null ? 0 : e.turn.longValue()));
            }
        } else if (("request.resolved".equals(e.kind) || "request.expired".equals(e.kind)
                || "request.cancelled".equals(e.kind)) && at >= 0) {
            active.remove(at);
        }
    }
}
