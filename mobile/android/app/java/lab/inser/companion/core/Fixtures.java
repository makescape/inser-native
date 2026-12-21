package lab.inser.companion.core;

import java.util.Arrays;
import java.util.Collections;
import java.util.LinkedHashMap;
import java.util.List;
import java.util.Map;

/**
 * États de capture pour la recette visuelle du coordinateur. Ils passent par
 * {@link Companion#restore} : la sélection est donc revalidée par le double exactement comme après
 * une recréation de l'activité. Acceptés seulement par un build débogable (extra
 * {@code inser.fixture}), jamais au démarrage normal.
 */
public final class Fixtures {
    public static final List<String> NAMES = Collections.unmodifiableList(Arrays.asList(
            "start", "hosts-phone", "hosts-tablet", "thread-b-phone", "thread-b-tablet", "thread-a-phone",
            "sessions-b-phone", "revoked", "expired", "out-of-scope"));

    private Fixtures() {
    }

    /** @return l'état à reprendre, vide pour un démarrage vierge, {@code null} si le nom est inconnu */
    public static Map<String, String> state(String name, String trialId) {
        if ("start".equals(name)) {
            return new LinkedHashMap<String, String>();
        }
        if ("hosts-phone".equals(name)) {
            return s(trialId, "dev-phone", "acct-alpha", "HOSTS", null, null, null);
        }
        if ("hosts-tablet".equals(name)) {
            return s(trialId, "dev-tablet", "acct-beta", "HOSTS", null, null, null);
        }
        if ("thread-b-phone".equals(name)) {
            return s(trialId, "dev-phone", "acct-alpha", "THREAD", "host-b", "proj-1", "ses-1");
        }
        if ("thread-b-tablet".equals(name)) {
            return s(trialId, "dev-tablet", "acct-beta", "THREAD", "host-b", "proj-1", "ses-1");
        }
        if ("thread-a-phone".equals(name)) {
            return s(trialId, "dev-phone", "acct-alpha", "THREAD", "host-a", "proj-1", "ses-1");
        }
        if ("sessions-b-phone".equals(name)) {
            return s(trialId, "dev-phone", "acct-alpha", "SESSIONS", "host-b", null, null);
        }
        if ("revoked".equals(name)) {
            return s(trialId, "dev-lost", "acct-alpha", "SESSIONS", "host-b", null, null);
        }
        if ("expired".equals(name)) {
            return s(trialId, "dev-old", "acct-beta", "SESSIONS", "host-b", null, null);
        }
        if ("out-of-scope".equals(name)) {
            return s(trialId, "dev-phone", "acct-alpha", "THREAD", "host-b", "proj-2", "ses-9");
        }
        return null;
    }

    private static Map<String, String> s(String trial, String device, String account, String dest, String host,
            String project, String session) {
        Map<String, String> m = new LinkedHashMap<String, String>();
        m.put("v", Companion.STATE_VERSION);
        m.put("trial", trial);
        m.put("device", device);
        m.put("account", account);
        m.put("dest", dest);
        if (host != null) {
            m.put("host", host);
        }
        if (project != null) {
            m.put("project", project);
        }
        if (session != null) {
            m.put("session", session);
        }
        return m;
    }
}
