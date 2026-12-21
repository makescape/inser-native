package lab.inser.companion.core;

import java.util.ArrayList;
import java.util.Collections;
import java.util.List;

/**
 * Ce que montre l'écran, calculé sans Android. Le téléphone affiche la liste ou le détail selon
 * {@link #dest}. La tablette affiche les deux volets à partir de {@link Dest#SESSIONS}. Les deux
 * formats exposent donc exactement les mêmes destinations.
 */
public final class Screen {
    public enum Dest { START, HOSTS, SESSIONS, THREAD }

    public static final class Action {
        public enum Type { START_TRIAL, OPEN_HOST, OPEN_SESSION }

        public final Type type;
        public final String a;
        public final String b;

        public Action(Type type, String a, String b) {
            this.type = type;
            this.a = a;
            this.b = b;
        }
    }

    public static final class Row {
        public enum Kind { INFO, SECTION, TRIAL, HOST, SESSION, EVENT, REQUEST, ERROR }

        /** Identifiant de test stable, exposé comme {@code resource-id} d'accessibilité. */
        public final String testId;
        public final Kind kind;
        public final Text title;
        public final Text subtitle;
        public final Text badge;
        public final Action action;
        public final boolean selected;

        public Row(String testId, Kind kind, Text title, Text subtitle, Text badge, Action action, boolean selected) {
            this.testId = testId;
            this.kind = kind;
            this.title = title;
            this.subtitle = subtitle;
            this.badge = badge;
            this.action = action;
            this.selected = selected;
        }

        @Override
        public String toString() {
            return testId + " | " + title + " | " + subtitle + " | " + badge;
        }
    }

    public final Dest dest;
    public final Text title;
    public final Text subtitle;
    /** En-tête du volet liste sur tablette (hôte courant). */
    public final Text listTitle;
    public final Text listSubtitle;
    public final Text trial;
    public final Text status;
    public final boolean error;
    public final boolean busy;
    public final boolean retry;
    public final boolean canGoBack;
    public final boolean canEndTrial;
    public final List<Row> list;
    public final List<Row> detail;

    Screen(Dest dest, Text title, Text subtitle, Text listTitle, Text listSubtitle, Text trial, Text status,
            boolean error, boolean busy, boolean retry, boolean canGoBack, boolean canEndTrial, List<Row> list,
            List<Row> detail) {
        this.dest = dest;
        this.title = title;
        this.subtitle = subtitle;
        this.listTitle = listTitle;
        this.listSubtitle = listSubtitle;
        this.trial = trial;
        this.status = status;
        this.error = error;
        this.busy = busy;
        this.retry = retry;
        this.canGoBack = canGoBack;
        this.canEndTrial = canEndTrial;
        this.list = Collections.unmodifiableList(new ArrayList<Row>(list));
        this.detail = Collections.unmodifiableList(new ArrayList<Row>(detail));
    }

    /** Tout le texte visible, sous forme stable : sert aux contrôles de fuite et aux preuves. */
    public String dump() {
        StringBuilder b = new StringBuilder();
        b.append("dest=").append(dest).append('\n');
        b.append("title=").append(title).append('\n');
        b.append("subtitle=").append(subtitle).append('\n');
        b.append("listTitle=").append(listTitle).append('\n');
        b.append("listSubtitle=").append(listSubtitle).append('\n');
        b.append("trial=").append(trial).append('\n');
        b.append("status=").append(status).append(error ? " [error]" : "").append(busy ? " [busy]" : "")
                .append(retry ? " [retry]" : "").append('\n');
        for (Row r : list) {
            b.append("list: ").append(r).append('\n');
        }
        for (Row r : detail) {
            b.append("detail: ").append(r).append('\n');
        }
        return b.toString();
    }
}
