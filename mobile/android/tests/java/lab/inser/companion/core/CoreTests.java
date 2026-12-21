package lab.inser.companion.core;

import java.io.File;
import java.lang.reflect.Method;
import java.lang.reflect.Modifier;
import java.nio.charset.StandardCharsets;
import java.nio.file.Files;
import java.util.ArrayList;
import java.util.Arrays;
import java.util.HashSet;
import java.util.LinkedHashMap;
import java.util.List;
import java.util.Map;
import java.util.Set;

import lab.inser.companion.core.Json.JsonException;
import lab.inser.companion.core.Screen.Dest;
import lab.inser.companion.core.Screen.Row;

/**
 * Tests natifs du cœur Android, exécutés sur JVM sans dépendance par {@code mobile/android/test.sh}.
 * Ils lisent les vrais fichiers de {@code mobile/contract/v1/}. Chaque test doit faire au moins
 * une assertion, sinon il échoue.
 *
 * <pre>java -cp &lt;classes&gt; lab.inser.companion.core.CoreTests &lt;mobile/contract/v1&gt; [filtre]</pre>
 */
public final class CoreTests {
    private static File contractDir;
    private static int checks;
    private static final List<String> failures = new ArrayList<String>();

    /** Textes qui ne doivent jamais apparaître : hors périmètre de dev-phone et dev-tablet. */
    static final String[] OUT_OF_SCOPE = {"réservé", "proj-2", "ses-9", "req-9", "prune"};

    public static void main(String[] args) throws Exception {
        if (args.length < 1) {
            System.err.println("usage : CoreTests <mobile/contract/v1> [filtre]");
            System.exit(2);
        }
        contractDir = new File(args[0]);
        String filter = args.length > 1 ? args[1] : "";
        int run = 0;
        int failed = 0;
        List<Method> tests = new ArrayList<Method>();
        for (Method m : CoreTests.class.getDeclaredMethods()) {
            if (m.getName().startsWith("test_") && Modifier.isStatic(m.getModifiers())) {
                tests.add(m);
            }
        }
        tests.sort((a, b) -> a.getName().compareTo(b.getName()));
        for (Method m : tests) {
            if (!m.getName().contains(filter)) {
                continue;
            }
            run++;
            int before = checks;
            failures.clear();
            try {
                m.invoke(null);
            } catch (java.lang.reflect.InvocationTargetException e) {
                failures.add("exception : " + e.getCause());
                e.getCause().printStackTrace();
            }
            if (checks == before) {
                failures.add("aucune assertion");
            }
            if (failures.isEmpty()) {
                System.out.println("ok   " + m.getName() + " (" + (checks - before) + " assertions)");
            } else {
                failed++;
                System.out.println("FAIL " + m.getName());
                for (String f : failures) {
                    System.out.println("     " + f);
                }
            }
        }
        System.out.println("tests : " + run + ", échecs : " + failed + ", assertions : " + checks);
        if (run == 0) {
            System.out.println("aucun test ne correspond au filtre « " + filter + " »");
            System.exit(1);
        }
        System.exit(failed == 0 ? 0 : 1);
    }

    static void check(boolean ok, String what) {
        checks++;
        if (!ok) {
            failures.add(what);
        }
    }

    static void eq(Object expected, Object actual, String what) {
        check(expected == null ? actual == null : expected.equals(actual),
                what + " : attendu <" + expected + ">, obtenu <" + actual + ">");
    }

    static String read(String name) throws Exception {
        return new String(Files.readAllBytes(new File(contractDir, name).toPath()), StandardCharsets.UTF_8);
    }

    static boolean throwsJson(String text) {
        try {
            Json.parse(text);
            return false;
        } catch (JsonException e) {
            return true;
        }
    }

    // ---------- contrat et décodage ----------

    static void test_contract_matches_client_types() throws Exception {
        String c = read("contract.json");
        try {
            Contract.verify(c);
            check(true, "contrat conforme");
        } catch (JsonException e) {
            check(false, "contract.json diverge des types du client : " + e.getMessage());
        }
        for (String[] mutation : new String[][] {
                {"\"diffLines\": 200", "\"diffLines\": 201"},
                {"\"revoked\": \"purge\"", "\"revoked\": \"reread\""},
                {"\"mobile_hello\": null", "\"mobile_hello\": \"sessions.read\""},
                {"\"unknownError\": \"receipt\"", "\"unknownError\": \"degrade\""}}) {
            check(c.contains(mutation[0]), "motif présent : " + mutation[0]);
            try {
                Contract.verify(c.replace(mutation[0], mutation[1]));
                check(false, "écart non détecté : " + mutation[1]);
            } catch (JsonException e) {
                check(true, "écart détecté");
            }
        }
        eq(Contract.Handling.RECEIPT, Contract.handling("code_inconnu"), "code inconnu");
    }

    static void test_every_contract_file_is_v1() throws Exception {
        for (String f : new String[] {"contract.json", "fixtures.json", "cases.json", "timeline.json"}) {
            eq(Contract.VERSION, Obj.parse(read(f)).str("contract"), f);
        }
    }

    static void test_json_is_strict() throws Exception {
        check(throwsJson("{\"a\":1,\"a\":2}"), "clé en double");
        check(throwsJson("{\"a\":1} x"), "contenu après la valeur");
        check(throwsJson("{\"a\":01}"), "zéro de tête");
        check(throwsJson("{\"a\":\"x\ny\"}"), "caractère de contrôle");
        check(throwsJson("{\"a\":99999999999999999999}"), "entier hors limite");
        check(throwsJson("[1,]"), "virgule finale");
        check(throwsJson("{'a':1}"), "apostrophes");
        StringBuilder deep = new StringBuilder();
        for (int k = 0; k < 40; k++) {
            deep.append('[');
        }
        for (int k = 0; k < 40; k++) {
            deep.append(']');
        }
        check(throwsJson(deep.toString()), "profondeur");
        Object v = Json.parse("{\"t\":\"t\\u00e9moin\",\"n\":-3,\"b\":true,\"z\":null}");
        eq("{\"t\":\"témoin\",\"n\":-3,\"b\":true,\"z\":null}", Json.write(v), "aller-retour");
        String fixtures = read("fixtures.json");
        check(Json.contains(Json.parse(fixtures), Json.parse(Json.write(Json.parse(fixtures)))), "fixtures relus");
        try {
            Obj.parse("{\"id\":\"Host-B\"}").id("id");
            check(false, "identifiant non opaque accepté");
        } catch (JsonException e) {
            check(true, "identifiant non opaque refusé");
        }
    }

    static void test_envelope_rules() throws Exception {
        eq("contract_incompatible", Wire.Reply.decode("{\"contract\":\"inser.mobile/2\",\"ok\":{}}").error.code,
                "autre version");
        eq(Wire.UNKNOWN, Wire.Reply.decode("{\"contract\":\"inser.mobile/1\",\"ok\":{},\"error\":{\"code\":\"x\"}}")
                .error.code, "enveloppe ambiguë");
        eq(Wire.UNKNOWN, Wire.Reply.decode("pas du json").error.code, "illisible");
        eq(Wire.UNKNOWN, Wire.Reply.decode("{\"contract\":\"inser.mobile/1\"}").error.code, "vide");
        Wire.Refusal r = Wire.Reply.decode("{\"contract\":\"inser.mobile/1\",\"error\":{\"code\":\"nouveau\"}}").error;
        eq(Contract.Handling.RECEIPT, r.handling(), "code inconnu : relire le reçu");
        check(Wire.Reply.decode("{\"contract\":\"inser.mobile/1\",\"ok\":{\"x\":1},\"extra\":2}").isOk(),
                "champ inconnu ignoré hors alerte");
    }

    static void test_alert_payload_is_exact() throws Exception {
        eq("alr-b-7d1", Wire.alertPayload("{\"contract\":\"inser.mobile/1\",\"alert\":\"alr-b-7d1\"}"), "alerte");
        for (String bad : new String[] {
                "{\"contract\":\"inser.mobile/1\",\"alert\":\"alr-b-7d1\",\"title\":\"cerise\"}",
                "{\"contract\":\"inser.mobile/2\",\"alert\":\"alr-b-7d1\"}",
                "{\"contract\":\"inser.mobile/1\",\"alert\":\"../x\"}",
                "{\"contract\":\"inser.mobile/1\"}"}) {
            try {
                Wire.alertPayload(bad);
                check(false, "alerte acceptée : " + bad);
            } catch (JsonException e) {
                check(true, "alerte refusée");
            }
        }
    }

    // ---------- rejeu de cases.json sur le double en lecture ----------

    static void test_cases_replay_on_read_double() throws Exception {
        Obj cases = Obj.parse(read("cases.json"));
        eq("fixtures.json", cases.str("fixtures"), "jeu des cas");
        int replayed = 0;
        int skipped = 0;
        int reencoded = 0;
        for (Obj kase : cases.objs("cases")) {
            DevDouble d = DevDouble.load(read("fixtures.json"));
            String id = kase.str("id");
            boolean stop = false;
            for (Obj step : kase.objs("steps")) {
                if (stop || step.has("hostAction")) {
                    stop = true;
                    skipped++;
                    continue;
                }
                String device = step.str("device");
                String account = step.has("account") ? step.str("account") : d.accountOf(device);
                String contract = step.has("contract") ? step.str("contract") : Contract.VERSION;
                String method = step.str("method");
                String reply;
                try {
                    reply = d.call(step.str("host"), device, account, contract, method,
                            Json.write(step.obj("params").raw()));
                } catch (DevDouble.WriteRefused w) {
                    // Écriture ou reçu servis seulement par le double Rust. Une erreur attendue ne
                    // change pas l'état et le cas continue ; un succès ou une perte l'arrête.
                    skipped++;
                    boolean errorExpected = step.has("expect") && step.obj("expect").has("error");
                    stop = !errorExpected;
                    continue;
                }
                if (step.has("lose")) {
                    check(false, id + " : réponse perdue sans écriture servie");
                    continue;
                }
                replayed++;
                Object expect = step.obj("expect").raw();
                Object actual = Json.parse(reply);
                check(Json.contains(expect, actual), id + " " + method + " : attendu " + Json.write(expect)
                        + ", obtenu " + reply);
                Object again = reencode(method, reply);
                if (again != null) {
                    reencoded++;
                    check(Json.contains(expect, again), id + " " + method + " : réencodage infidèle " + Json.write(again));
                }
            }
        }
        System.out.println("     cases.json : " + replayed + " étapes rejouées, " + reencoded
                + " réencodées, " + skipped + " réservées au double Rust (écriture, reçu, action d'hôte)");
        check(replayed >= 40, "au moins 40 étapes de lecture rejouées, obtenu " + replayed);
    }

    /** Décode avec les types du client puis réencode l'enveloppe complète. */
    static Object reencode(String method, String raw) throws JsonException {
        Wire.Reply r = Wire.Reply.decode(raw);
        Map<String, Object> env = new LinkedHashMap<String, Object>();
        env.put("contract", Contract.VERSION);
        if (!r.isOk()) {
            env.put("error", r.error.toJson());
            return env;
        }
        Object ok;
        if (Contract.HELLO.equals(method)) {
            ok = Wire.Hello.from(r.ok).toJson();
        } else if (Contract.SESSIONS.equals(method)) {
            ok = Wire.Sessions.from(r.ok).toJson();
        } else if (Contract.SNAPSHOT.equals(method)) {
            ok = Wire.Snapshot.from(r.ok).toJson();
        } else if (Contract.EVENTS.equals(method)) {
            ok = Wire.Page.from(r.ok).toJson();
        } else if (Contract.REQUEST.equals(method)) {
            ok = Wire.RequestView.from(r.ok).toJson();
        } else if (Contract.ALERT_OPEN.equals(method)) {
            ok = Wire.AlertRef.from(r.ok).toJson();
        } else {
            return null;
        }
        env.put("ok", ok);
        return env;
    }

    static void test_double_never_serves_writes() throws Exception {
        DevDouble d = DevDouble.load(read("fixtures.json"));
        String decide = "{\"requestId\":\"req-1\",\"revision\":2,\"decision\":\"allow\",\"scope\":\"once\",\"key\":\"k\"}";
        try {
            d.call("host-b", "dev-phone", "acct-alpha", Contract.VERSION, Contract.DECIDE, decide);
            check(false, "écriture servie");
        } catch (DevDouble.WriteRefused e) {
            check(true, "écriture refusée");
        }
        String revoked = d.call("host-b", "dev-lost", "acct-alpha", Contract.VERSION, Contract.DECIDE, decide);
        eq("revoked", Wire.Reply.decode(revoked).error.code, "contrôle d'accès avant tout");
        check(!Companion.ALLOWED.contains(Contract.DECIDE) && !Companion.ALLOWED.contains(Contract.RECEIPT),
                "le client n'envoie ni décision ni reçu");
    }

    // ---------- rejeu de timeline.json ----------

    static void test_timeline_replay() throws Exception {
        Obj t = Obj.parse(read("timeline.json"));
        Obj follow = t.obj("follow");
        Timeline tl = new Timeline(follow.id("hostId"), follow.id("sessionId"));
        DevDouble d = DevDouble.load(read("fixtures.json"));
        int steps = 0;
        for (Obj step : t.objs("steps")) {
            String id = step.str("id");
            Timeline.Result r;
            if (step.has("snapshot")) {
                Wire.Snapshot s = Wire.Snapshot.from(step.obj("snapshot"));
                if (step.has("snapshotFromHost")) {
                    Obj from = step.obj("snapshotFromHost");
                    String reply = d.call(from.id("host"), from.id("device"), d.accountOf(from.id("device")),
                            Contract.VERSION, Contract.SNAPSHOT, "{\"sessionId\":\"" + from.id("sessionId") + "\"}");
                    check(Json.contains(step.obj("snapshot").raw(), Obj.parse(reply).obj("ok").raw()),
                            id + " : instantané du double");
                }
                r = tl.applySnapshot(s);
            } else {
                r = tl.applyPage(Wire.Page.from(step.obj("page")));
            }
            Obj e = step.obj("expect");
            eq(e.str("outcome"), r.outcome.name().toLowerCase(java.util.Locale.ROOT), id + " outcome");
            if (e.has("added")) {
                eq(e.num("added"), (long) r.added, id + " added");
                eq(e.num("duplicates"), (long) r.duplicates, id + " duplicates");
            }
            eq(Json.write(e.obj("cursor").raw()), Json.write(tl.cursor().toJson()), id + " cursor");
            List<Object> seqs = new ArrayList<Object>();
            for (Wire.Event ev : tl.events()) {
                seqs.add(ev.seq);
            }
            eq(Json.write(e.arr("seqs")), Json.write(seqs), id + " seqs");
            List<Object> active = new ArrayList<Object>();
            for (Wire.ActiveRequest a : tl.active()) {
                active.add(a.toJson());
            }
            eq(Json.write(e.arr("active")), Json.write(active), id + " active");
            steps++;
        }
        eq(10, steps, "étapes de timeline.json");
    }

    // ---------- contrôleur : banc de test ----------

    static final class Rig implements Companion.Port, Companion.Store {
        final DevDouble dbl;
        final Companion c;
        final List<Companion.Call> queue = new ArrayList<Companion.Call>();
        Map<String, String> stored = new LinkedHashMap<String, String>();
        int trials;

        Rig() throws Exception {
            this(true);
        }

        Rig(boolean available) throws Exception {
            dbl = DevDouble.load(read("fixtures.json"));
            c = new Companion(this, () -> String.format("trial-%08x", ++trials), dbl.devices(), dbl.hostIds(),
                    dbl.nowMs, available);
            c.setStore(this);
        }

        @Override
        public void send(Companion.Call call) {
            queue.add(call);
        }

        @Override
        public void save(Map<String, String> state) {
            stored = new LinkedHashMap<String, String>(state);
        }

        @Override
        public void clear() {
            stored = new LinkedHashMap<String, String>();
        }

        String reply(Companion.Call call) {
            return dbl.call(call.host, call.device, call.account, call.contract, call.method, call.params);
        }

        void answer(Companion.Call call) {
            queue.remove(call);
            c.deliver(call.id, reply(call));
        }

        void pump() {
            for (int guard = 0; !queue.isEmpty(); guard++) {
                if (guard > 200) {
                    throw new IllegalStateException("boucle d'appels");
                }
                answer(queue.get(0));
            }
        }

        Companion.Call take(String host, String method) {
            for (Companion.Call call : queue) {
                if (call.host.equals(host) && call.method.equals(method)) {
                    queue.remove(call);
                    return call;
                }
            }
            throw new IllegalStateException("appel absent : " + host + " " + method);
        }

        Screen screen() {
            return c.screen();
        }

        String dump() {
            return c.screen().dump();
        }

        Rig phoneOnThreadB() {
            c.startTrial("dev-phone");
            pump();
            c.openHost("host-b");
            pump();
            c.openSession("host-b", "ses-1");
            pump();
            return this;
        }
    }

    static void noLeak(String dump, String where) {
        for (String s : OUT_OF_SCOPE) {
            check(!dump.contains(s), where + " : « " + s + " » visible\n" + dump);
        }
    }

    static void readsOnly(Rig rig, String where) {
        for (String s : rig.c.sent()) {
            String method = s.substring(s.indexOf(' ') + 1);
            check(Companion.ALLOWED.contains(method), where + " : méthode envoyée " + method);
        }
        for (String s : rig.dbl.calls()) {
            check(!s.endsWith(Contract.DECIDE) && !s.endsWith(Contract.RECEIPT), where + " : écriture " + s);
        }
    }

    static Row row(List<Row> rows, String testId) {
        for (Row r : rows) {
            if (r.testId.equals(testId)) {
                return r;
            }
        }
        return null;
    }

    // ---------- MOB-04.1 démarrage vierge ----------

    static void test_mob04_1_blank_start_shows_no_profile_data() throws Exception {
        Rig rig = new Rig();
        check(!rig.c.restore(new LinkedHashMap<String, String>()), "état vide : rien à reprendre");
        Screen s = rig.screen();
        eq(Dest.START, s.dest, "destination");
        String dump = s.dump();
        for (String data : new String[] {"Atelier", "host-a", "host-b", "proj-1", "demo", "Fil", "cerise", "pomme",
                "témoin", "ses-1", "req-1"}) {
            check(!dump.contains(data), "donnée d'hôte visible au démarrage : " + data);
        }
        check(s.trial == null && !s.canGoBack && !s.canEndTrial, "aucun essai, aucun retour");
        eq(0, rig.c.sent().size(), "aucun appel avant une action délibérée");
        eq(0, rig.dbl.calls().size(), "double non sollicité");
        eq(0, rig.c.saveState().size(), "rien à sauver");
        eq("start.unpaired", s.list.get(0).testId, "état d'association en premier");
        check(row(s.list, "trial.dev-phone") != null && row(s.list, "trial.dev-tablet") != null, "essais proposés");
    }

    static void test_mob04_1_trial_is_deliberate_and_identified() throws Exception {
        Rig rig = new Rig();
        rig.c.startTrial("dev-inconnu");
        eq(Dest.START, rig.c.dest(), "appareil inconnu refusé");
        rig.c.act(row(rig.screen().list, "trial.dev-phone").action);
        eq(Dest.HOSTS, rig.c.dest(), "essai lancé");
        String banner = String.valueOf(rig.screen().trial);
        check(banner.contains("trial-00000001") && banner.contains("dev-phone") && banner.contains("acct-alpha")
                && banner.contains(Contract.VERSION), "essai identifié : " + banner);
        rig.pump();
        rig.c.endTrial();
        eq(Dest.START, rig.c.dest(), "fin d'essai");
        eq(0, rig.stored.size(), "sélection effacée");
        check(!rig.dump().contains("Atelier"), "plus rien de l'hôte");
    }

    static void test_contract_asset_mismatch_disables_trial() throws Exception {
        Rig rig = new Rig(false);
        rig.c.startTrial("dev-phone");
        Screen s = rig.screen();
        eq(Dest.START, s.dest, "essai désactivé");
        eq("err_contract_asset()", String.valueOf(s.status), "erreur explicite");
        check(s.error && row(s.list, "trial.dev-phone") == null, "aucun essai proposé");
        eq(0, rig.c.sent().size(), "aucun appel");
    }

    // ---------- navigation sur le double ----------

    static void test_phone_reads_thread_of_b_only() throws Exception {
        Rig rig = new Rig();
        rig.c.startTrial("dev-phone");
        rig.pump();
        Screen hosts = rig.screen();
        Row a = row(hosts.list, "host.host-a");
        Row b = row(hosts.list, "host.host-b");
        check(a != null && b != null, "deux hôtes");
        eq("Atelier", a.title.toString(), "libellé A");
        eq("Atelier", b.title.toString(), "libellé B homonyme");
        eq("host_subtitle(host-a, rights_read())", a.subtitle.toString(), "A distingué par son identifiant");
        eq("host_subtitle(host-b, rights_decide())", b.subtitle.toString(), "B distingué par son identifiant");
        rig.c.act(b.action);
        rig.pump();
        Screen sessions = rig.screen();
        eq(Dest.SESSIONS, sessions.dest, "liste des sessions");
        check(row(sessions.list, "session.host-b.ses-1") != null && row(sessions.list, "session.host-b.ses-2") != null,
                "sessions de B");
        rig.c.act(row(sessions.list, "session.host-b.ses-1").action);
        rig.pump();
        Screen thread = rig.screen();
        eq(Dest.THREAD, thread.dest, "fil");
        String dump = thread.dump();
        check(dump.contains("cerise"), "texte témoin de B");
        check(!dump.contains("pomme"), "aucun texte de A");
        noLeak(dump, "fil de B");
        eq("thread_subtitle(Atelier, host-b, demo)", String.valueOf(thread.subtitle), "hôte stable affiché");
        check(row(thread.detail, "request.host-b.ses-1.req-1") != null, "demande active de B");
        check(row(thread.detail, "request.host-b.ses-1.req-2") == null, "demande expirée absente");
        long last = 0;
        for (Row r : thread.detail) {
            if (r.kind == Row.Kind.EVENT) {
                long seq = Long.parseLong(r.testId.substring(r.testId.lastIndexOf('.') + 1));
                check(seq == last + 1, "ordre et unicité des événements");
                last = seq;
            }
        }
        eq(7L, last, "sept événements");
        readsOnly(rig, "navigation");
    }

    static void test_back_stack_is_consistent() throws Exception {
        Rig rig = new Rig().phoneOnThreadB();
        check(rig.screen().canGoBack, "retour possible depuis le fil");
        check(rig.c.back(), "retour fil");
        eq(Dest.SESSIONS, rig.c.dest(), "sessions");
        check(!rig.dump().contains("cerise"), "fil quitté");
        check(rig.c.back(), "retour sessions");
        eq(Dest.HOSTS, rig.c.dest(), "hôtes");
        check(!rig.c.back(), "racine : le système ferme l'activité");
        eq(Dest.HOSTS, rig.c.dest(), "racine inchangée");
        check(!rig.screen().canGoBack, "plus de rappel de retour");
        readsOnly(rig, "retour");
    }

    // ---------- MOB-04.2 recréation, reprise, multi-fenêtre ----------

    static void test_mob04_2_recreation_rereads_b_without_writing() throws Exception {
        Rig before = new Rig().phoneOnThreadB();
        Map<String, String> saved = before.c.saveState();
        eq("THREAD", saved.get("dest"), "destination sauvée");
        eq("host-b", saved.get("host"), "hôte sauvé");
        eq("ses-1", saved.get("session"), "session sauvée");
        for (String v : saved.values()) {
            check(!v.contains("cerise") && !v.contains("Atelier") && !v.contains("Fil"),
                    "aucun contenu dans l'état sauvé : " + v);
        }
        eq(saved, before.stored, "même sélection persistée");

        // Processus tué puis activité recréée : nouveau contrôleur, nouvel état mémoire.
        Rig after = new Rig();
        check(after.c.restore(saved), "reprise acceptée");
        Screen pending = after.screen();
        eq(Dest.THREAD, pending.dest, "destination conservée");
        eq("title_restoring()", String.valueOf(pending.title), "rien d'affiché avant revalidation");
        check(!pending.dump().contains("cerise") && pending.detail.isEmpty(), "fil non affiché avant relecture");
        after.pump();
        Screen s = after.screen();
        eq(Dest.THREAD, s.dest, "fil de B relu");
        eq("Fil témoin", String.valueOf(s.title), "titre");
        check(s.dump().contains("cerise") && !s.dump().contains("pomme"), "contenu de B seulement");
        noLeak(s.dump(), "après recréation");
        readsOnly(after, "recréation");
        eq(before.screen().dump().replace("trial-00000001", "x"), s.dump().replace("trial-00000001", "x"),
                "même écran avant et après recréation");
        check(after.c.back(), "retour cohérent après recréation");
        eq(Dest.SESSIONS, after.c.dest(), "retour vers les sessions de B");
        check(row(after.screen().list, "session.host-b.ses-1") != null, "sessions de B");
    }

    static void test_mob04_2_config_change_resume_catches_up_reads_only() throws Exception {
        Rig rig = new Rig().phoneOnThreadB();
        String before = rig.dump();
        int sent = rig.c.sent().size();
        rig.c.resume();
        rig.pump();
        List<String> extra = rig.c.sent().subList(sent, rig.c.sent().size());
        check(extra.contains("host-b mobile_events"), "rattrapage par curseur : " + extra);
        check(!extra.contains("host-b mobile_snapshot"), "pas d'instantané inutile : " + extra);
        eq(before, rig.dump(), "aucun doublon après reprise");
        readsOnly(rig, "reprise");
    }

    static void test_mob04_2_memory_trim_rereads_thread() throws Exception {
        Rig rig = new Rig().phoneOnThreadB();
        String before = rig.dump();
        rig.c.trimMemory();
        check(!rig.dump().contains("cerise"), "fil libéré de la mémoire");
        eq(Dest.THREAD, rig.c.dest(), "destination conservée");
        rig.c.resume();
        rig.pump();
        eq(before, rig.dump(), "fil relu à l'identique");
        readsOnly(rig, "mémoire libérée");
    }

    static void test_mob04_2_tablet_and_phone_same_destinations() throws Exception {
        Rig phone = new Rig();
        Rig tablet = new Rig();
        phone.c.restore(Fixtures.state("thread-b-phone", "trial-00000001"));
        tablet.c.restore(Fixtures.state("thread-b-tablet", "trial-00000001"));
        phone.pump();
        tablet.pump();
        Screen p = phone.screen();
        Screen t = tablet.screen();
        eq(Dest.THREAD, p.dest, "téléphone");
        eq(Dest.THREAD, t.dest, "tablette");
        eq(ids(p.list), ids(t.list), "mêmes sessions autorisées");
        eq(eventIds(p.detail), eventIds(t.detail), "même fil");
        eq("host_subtitle(host-b, rights_read())", String.valueOf(t.listSubtitle), "tablette en lecture seule");
        eq("request_read_only()", String.valueOf(row(t.detail, "request.host-b.ses-1.req-1").subtitle),
                "aucune réponse proposée sur la tablette");
        noLeak(p.dump(), "téléphone");
        noLeak(t.dump(), "tablette");
        readsOnly(phone, "téléphone");
        readsOnly(tablet, "tablette");
    }

    static List<String> ids(List<Row> rows) {
        List<String> out = new ArrayList<String>();
        for (Row r : rows) {
            out.add(r.testId);
        }
        return out;
    }

    static List<String> eventIds(List<Row> rows) {
        List<String> out = new ArrayList<String>();
        for (Row r : rows) {
            if (r.kind == Row.Kind.EVENT || r.kind == Row.Kind.REQUEST) {
                out.add(r.testId);
            }
        }
        return out;
    }

    // ---------- réponses tardives, clics rapides ----------

    static void test_late_reply_from_a_never_reaches_b() throws Exception {
        Rig rig = new Rig();
        rig.c.startTrial("dev-phone");
        rig.pump();
        rig.c.openHost("host-a");
        Companion.Call lateSessions = rig.take("host-a", Contract.SESSIONS);
        rig.c.back();
        rig.c.openHost("host-b");
        rig.pump();
        rig.answer(lateSessions);
        Screen s = rig.screen();
        check(row(s.list, "session.host-a.ses-1") == null, "liste de A ignorée");
        check(row(s.list, "session.host-b.ses-1") != null, "liste de B conservée");
        eq("Atelier", String.valueOf(s.title), "titre");
        eq("host_subtitle(host-b, rights_decide())", String.valueOf(s.subtitle), "toujours B");

        // Instantané de A arrivé pendant la lecture de B.
        rig.c.back();
        rig.c.openHost("host-a");
        rig.pump();
        rig.c.openSession("host-a", "ses-1");
        Companion.Call lateSnapshot = rig.take("host-a", Contract.SNAPSHOT);
        rig.c.back();
        rig.c.back();
        rig.c.openHost("host-b");
        rig.pump();
        rig.c.openSession("host-b", "ses-1");
        rig.pump();
        rig.answer(lateSnapshot);
        String dump = rig.dump();
        check(dump.contains("cerise") && !dump.contains("pomme"), "fil de B intact :\n" + dump);
        eq(0, rig.c.pendingCount(), "aucun appel en suspens");
        readsOnly(rig, "réponse tardive");
    }

    static void test_rapid_clicks_open_one_destination() throws Exception {
        Rig rig = new Rig();
        rig.c.startTrial("dev-phone");
        rig.pump();
        Screen hosts = rig.screen();
        rig.c.act(row(hosts.list, "host.host-a").action);
        rig.c.act(row(hosts.list, "host.host-b").action);
        rig.pump();
        eq("host_subtitle(host-a, rights_read())", String.valueOf(rig.screen().subtitle), "premier clic retenu");
        rig.c.openSession("host-b", "ses-1");
        eq(Dest.SESSIONS, rig.c.dest(), "clic périmé vers B ignoré");
        Screen sessions = rig.screen();
        int before = rig.c.sent().size();
        rig.c.act(row(sessions.list, "session.host-a.ses-1").action);
        rig.c.act(row(sessions.list, "session.host-a.ses-1").action);
        long snapshots = rig.c.sent().subList(before, rig.c.sent().size()).stream()
                .filter(x -> x.endsWith(Contract.SNAPSHOT)).count();
        eq(1L, snapshots, "double appui : un seul instantané");
        rig.pump();
        String dump = rig.dump();
        check(dump.contains("pomme") && !dump.contains("cerise"), "fil de A seulement");
        check(rig.c.back(), "un seul niveau à dépiler");
        eq(Dest.SESSIONS, rig.c.dest(), "pas d'écran dupliqué");
        readsOnly(rig, "clics rapides");
    }

    // ---------- refus, perte de droits, interruption ----------

    static void test_tablet_refusal_on_a_is_explicit() throws Exception {
        Rig rig = new Rig();
        rig.c.startTrial("dev-tablet");
        rig.pump();
        Screen s = rig.screen();
        Row a = row(s.list, "host.host-a");
        eq(Row.Kind.ERROR, a.kind, "A refusé");
        eq("err_not_paired()", String.valueOf(a.subtitle), "message explicite");
        check(a.action == null, "A non ouvrable");
        rig.c.openHost("host-a");
        eq(Dest.HOSTS, rig.c.dest(), "aucune navigation vers A");
        eq("host_subtitle(host-b, rights_read())", String.valueOf(row(s.list, "host.host-b").subtitle), "B lisible");
        readsOnly(rig, "tablette");
    }

    static void test_revoked_device_is_purged() throws Exception {
        Rig rig = new Rig();
        check(rig.c.restore(Fixtures.state("revoked", "trial-00000009")), "reprise de dev-lost");
        rig.pump();
        Screen s = rig.screen();
        eq(Dest.HOSTS, s.dest, "sortie de l'hôte révoqué");
        eq("err_revoked()", String.valueOf(s.status), "révocation annoncée");
        check(s.error && !s.retry, "pas de nouvel essai automatique");
        eq(Row.Kind.ERROR, row(s.list, "host.host-b").kind, "B refusé");
        check(!s.dump().contains("Fil") && !s.dump().contains("Atelier"), "aucune donnée de B");
        check(!rig.stored.containsKey("host"), "sélection de B retirée");
        readsOnly(rig, "révocation");
    }

    static void test_revocation_while_reading_purges_thread() throws Exception {
        Rig rig = new Rig().phoneOnThreadB();
        rig.c.resume();
        Companion.Call hello = rig.take("host-b", Contract.HELLO);
        rig.c.deliver(hello.id, "{\"contract\":\"inser.mobile/1\",\"error\":{\"code\":\"revoked\"}}");
        rig.pump();
        Screen s = rig.screen();
        eq(Dest.HOSTS, s.dest, "fil fermé");
        check(!s.dump().contains("cerise"), "fil purgé");
        eq("err_revoked()", String.valueOf(s.status), "révocation annoncée");
        check(!rig.stored.containsKey("session"), "session retirée de l'état sauvé");
    }

    static void test_expired_grant_is_explicit() throws Exception {
        Rig rig = new Rig();
        rig.c.restore(Fixtures.state("expired", "trial-00000009"));
        rig.pump();
        Screen s = rig.screen();
        eq(Dest.HOSTS, s.dest, "sortie de l'hôte");
        eq("err_grant_expired()", String.valueOf(s.status), "association expirée");
        readsOnly(rig, "expiration");
    }

    static void test_account_mismatch_is_not_paired() throws Exception {
        Map<String, String> s = Fixtures.state("thread-b-phone", "trial-00000009");
        s.put("account", "acct-beta");
        Rig rig = new Rig();
        check(rig.c.restore(s), "reprise tentée");
        rig.pump();
        eq(Dest.HOSTS, rig.c.dest(), "revalidation refusée");
        eq("err_not_paired()", String.valueOf(rig.screen().status), "autre compte refusé");
        check(!rig.dump().contains("cerise"), "aucune donnée");
    }

    static void test_out_of_scope_selection_reveals_nothing() throws Exception {
        Rig rig = new Rig();
        rig.c.restore(Fixtures.state("out-of-scope", "trial-00000009"));
        Screen pending = rig.screen();
        noLeak(pending.dump(), "avant revalidation");
        rig.pump();
        Screen s = rig.screen();
        eq(Dest.SESSIONS, s.dest, "retour à la liste de B");
        eq("restore_lost()", String.valueOf(s.status), "sélection perdue annoncée");
        noLeak(s.dump(), "après revalidation");
        readsOnly(rig, "hors périmètre");
    }

    static void test_tampered_state_gives_blank_start() throws Exception {
        String[][] edits = {{"session", "../ses-1"}, {"account", "ACCT"}, {"device", "dev-x"}, {"dest", "START"},
                {"dest", "BOARD"}, {"v", "2"}, {"host", "host-z"}, {"trial", "essai"}};
        for (String[] e : edits) {
            Rig rig = new Rig();
            rig.stored.put("marqueur", "x");
            Map<String, String> s = Fixtures.state("thread-b-phone", "trial-00000009");
            s.put(e[0], e[1]);
            check(!rig.c.restore(s), "état refusé : " + e[0] + "=" + e[1]);
            eq(Dest.START, rig.c.dest(), "démarrage vierge");
            eq(0, rig.c.sent().size(), "aucun appel");
            eq(0, rig.stored.size(), "état persistant effacé");
        }
    }

    static void test_unreachable_host_then_deliberate_retry() throws Exception {
        Rig rig = new Rig();
        rig.c.startTrial("dev-phone");
        rig.pump();
        rig.c.openHost("host-b");
        Companion.Call call = rig.take("host-b", Contract.SESSIONS);
        rig.c.fail(call.id);
        Screen s = rig.screen();
        eq("err_unavailable()", String.valueOf(s.status), "hôte injoignable");
        check(s.retry && s.error, "nouvel essai proposé");
        eq(Dest.SESSIONS, s.dest, "aucune bascule vers un autre hôte");
        eq(0, rig.queue.size(), "rien n'est rejoué seul");
        rig.c.retry();
        rig.pump();
        check(row(rig.screen().list, "session.host-b.ses-1") != null, "liste relue");
        check(rig.screen().status == null, "erreur effacée");
        readsOnly(rig, "injoignable");
    }

    static void test_unreachable_on_resume_keeps_view() throws Exception {
        Rig rig = new Rig().phoneOnThreadB();
        rig.c.resume();
        rig.c.fail(rig.take("host-b", Contract.HELLO).id);
        rig.pump();
        Screen s = rig.screen();
        eq(Dest.THREAD, s.dest, "fil conservé hors ligne");
        eq("err_unavailable()", String.valueOf(s.status), "état hors ligne visible");
    }

    static void test_interrupted_restore_then_resume() throws Exception {
        Rig rig = new Rig();
        rig.c.restore(Fixtures.state("thread-b-phone", "trial-00000009"));
        rig.c.fail(rig.take("host-b", Contract.HELLO).id);
        rig.pump();
        Screen s = rig.screen();
        eq(Dest.THREAD, s.dest, "destination gardée");
        eq("title_restoring()", String.valueOf(s.title), "toujours non revalidée");
        check(!s.dump().contains("cerise"), "aucune donnée non revalidée");
        rig.c.retry();
        rig.pump();
        check(rig.dump().contains("cerise"), "reprise après interruption");
        readsOnly(rig, "interruption");
    }

    static void test_snapshot_from_other_session_is_rejected() throws Exception {
        Rig rig = new Rig();
        rig.c.startTrial("dev-phone");
        rig.pump();
        rig.c.openHost("host-b");
        rig.pump();
        rig.c.openSession("host-b", "ses-1");
        Companion.Call call = rig.take("host-b", Contract.SNAPSHOT);
        String foreign = rig.dbl.call("host-a", "dev-phone", "acct-alpha", Contract.VERSION, Contract.SNAPSHOT,
                "{\"sessionId\":\"ses-1\"}");
        rig.c.deliver(call.id, foreign);
        String dump = rig.dump();
        check(!dump.contains("pomme"), "réponse d'un autre hôte ignorée");
        eq("err_unknown()", String.valueOf(rig.screen().status), "anomalie signalée");
    }

    // ---------- MOB-04.3 accessibilité et identifiants ----------

    static void test_mob04_3_rows_are_identifiable_and_ordered() throws Exception {
        List<Screen> screens = new ArrayList<Screen>();
        Rig rig = new Rig();
        screens.add(rig.screen());
        rig.c.startTrial("dev-phone");
        rig.pump();
        screens.add(rig.screen());
        rig.c.openHost("host-b");
        rig.pump();
        screens.add(rig.screen());
        rig.c.openSession("host-b", "ses-1");
        rig.pump();
        screens.add(rig.screen());
        Rig refused = new Rig();
        refused.c.restore(Fixtures.state("revoked", "trial-00000009"));
        refused.pump();
        screens.add(refused.screen());
        for (Screen s : screens) {
            Set<String> seen = new HashSet<String>();
            for (Row r : concat(s.list, s.detail)) {
                check(r.testId.matches("[a-z0-9.-]+"), "identifiant stable : " + r.testId);
                check(seen.add(r.testId), "identifiant unique : " + r.testId);
                check(r.title != null && !r.title.toString().isEmpty(), "titre lisible : " + r.testId);
            }
            check(s.title != null && !s.title.toString().isEmpty(), "titre d'écran");
            if (s.error) {
                check(s.status != null && s.status.msg != null && s.status.msg.name().startsWith("ERR_"),
                        "erreur nommée : " + s.status);
            }
        }
        List<Row> thread = screens.get(3).detail;
        int events = ids(thread).indexOf("thread.events.host-b.ses-1");
        int requests = ids(thread).indexOf("thread.requests.host-b.ses-1");
        check(events >= 0 && requests > events, "ordre : fil puis demandes");
        eq(Row.Kind.SECTION, thread.get(events).kind, "titre de section");
    }

    static List<Row> concat(List<Row> a, List<Row> b) {
        List<Row> out = new ArrayList<Row>(a);
        out.addAll(b);
        return out;
    }

    static void test_mob04_3_every_label_key_is_used_consistently() throws Exception {
        Set<String> names = new HashSet<String>();
        for (Msg m : Msg.values()) {
            check(m.res().matches("[a-z0-9_]+"), "nom de ressource : " + m.res());
            check(names.add(m.res()), "nom unique : " + m.res());
        }
        check(names.containsAll(Arrays.asList("err_revoked", "err_not_paired", "err_grant_expired",
                "err_unavailable", "action_open_session")), "libellés d'erreur et d'action présents");
    }

    static void test_fixtures_land_where_documented() throws Exception {
        String[][] expected = {{"start", "START"}, {"hosts-phone", "HOSTS"}, {"hosts-tablet", "HOSTS"},
                {"thread-b-phone", "THREAD"}, {"thread-b-tablet", "THREAD"}, {"thread-a-phone", "THREAD"},
                {"sessions-b-phone", "SESSIONS"}, {"revoked", "HOSTS"}, {"expired", "HOSTS"},
                {"out-of-scope", "SESSIONS"}};
        eq(Fixtures.NAMES.size(), expected.length, "toutes les fixtures sont vérifiées");
        for (String[] e : expected) {
            Rig rig = new Rig();
            Map<String, String> s = Fixtures.state(e[0], "trial-00000009");
            check(s != null, "fixture connue : " + e[0]);
            rig.c.restore(s);
            rig.pump();
            eq(e[1], rig.c.dest().name(), "fixture " + e[0]);
            noLeak(rig.dump(), "fixture " + e[0]);
            readsOnly(rig, "fixture " + e[0]);
            if (e[0].equals("thread-a-phone")) {
                check(rig.dump().contains("pomme") && !rig.dump().contains("cerise"), "fil de A seul");
            }
        }
        check(Fixtures.state("inconnue", "trial-00000009") == null, "fixture inconnue ignorée");
    }

    static void test_end_trial_drops_late_replies() throws Exception {
        Rig rig = new Rig();
        rig.c.startTrial("dev-phone");
        List<Companion.Call> late = new ArrayList<Companion.Call>(rig.queue);
        rig.queue.clear();
        rig.c.endTrial();
        for (Companion.Call call : late) {
            rig.c.deliver(call.id, rig.reply(call));
        }
        Screen s = rig.screen();
        eq(Dest.START, s.dest, "démarrage");
        check(!s.dump().contains("Atelier"), "réponses tardives d'un essai terminé ignorées");
    }
}
