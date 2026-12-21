package lab.inser.companion.app;

import android.content.Context;
import android.content.SharedPreferences;
import android.os.Handler;
import android.os.Looper;

import java.io.ByteArrayOutputStream;
import java.io.IOException;
import java.io.InputStream;
import java.security.SecureRandom;
import java.util.Collections;
import java.util.LinkedHashMap;
import java.util.List;
import java.util.Locale;
import java.util.Map;
import java.util.concurrent.ExecutorService;
import java.util.concurrent.Executors;

import lab.inser.companion.core.Companion;
import lab.inser.companion.core.Contract;
import lab.inser.companion.core.DevDouble;

/**
 * Ce qui survit à une recréation de l'activité (rotation, multi-fenêtre) : le contrôleur, le
 * double local et son exécuteur. Après une mort du processus, seul l'état d'identifiants revient
 * (Bundle ou préférences privées), puis il est revalidé auprès de l'hôte.
 */
final class Holder {
    static final String PREFS = "inser.companion.selection";
    static final String CONTRACT_ASSET = "contract/v1/contract.json";
    static final String FIXTURES_ASSET = "contract/v1/fixtures.json";

    final Companion companion;
    private final DevDouble dbl;
    private final ExecutorService exec;
    private final Handler main = new Handler(Looper.getMainLooper());
    private final SharedPreferences prefs;

    private Holder(Context app) {
        prefs = app.getSharedPreferences(PREFS, Context.MODE_PRIVATE);
        exec = Executors.newSingleThreadExecutor();
        DevDouble d = null;
        boolean ok = false;
        try {
            Contract.verify(asset(app, CONTRACT_ASSET));
            d = DevDouble.load(asset(app, FIXTURES_ASSET));
            ok = true;
        } catch (Exception e) {
            d = null;
        }
        dbl = d;
        final SecureRandom random = new SecureRandom();
        List<DevDouble.Device> devices = d == null ? Collections.<DevDouble.Device>emptyList() : d.devices();
        List<String> hosts = d == null ? Collections.<String>emptyList() : d.hostIds();
        companion = new Companion(new Companion.Port() {
            @Override
            public void send(final Companion.Call call) {
                exec.execute(new Runnable() {
                    @Override
                    public void run() {
                        String reply;
                        try {
                            reply = Holder.this.dbl.call(call.host, call.device, call.account, call.contract, call.method,
                                    call.params);
                        } catch (RuntimeException e) {
                            reply = null;
                        }
                        final String r = reply;
                        main.post(new Runnable() {
                            @Override
                            public void run() {
                                if (r == null) {
                                    Holder.this.companion.fail(call.id);
                                } else {
                                    Holder.this.companion.deliver(call.id, r);
                                }
                            }
                        });
                    }
                });
            }
        }, new Companion.Ids() {
            @Override
            public String newTrialId() {
                return String.format(Locale.ROOT, "trial-%08x", random.nextInt());
            }
        }, devices, hosts, d == null ? 0 : d.nowMs, ok);
        companion.setStore(new Companion.Store() {
            @Override
            public void save(Map<String, String> state) {
                SharedPreferences.Editor e = prefs.edit().clear();
                for (Map.Entry<String, String> s : state.entrySet()) {
                    e.putString(s.getKey(), s.getValue());
                }
                e.apply();
            }

            @Override
            public void clear() {
                prefs.edit().clear().apply();
            }
        });
    }

    static Holder create(Context app) {
        return new Holder(app.getApplicationContext());
    }

    /** Sélection persistée : identifiants seulement, aucun contenu de l'hôte. */
    Map<String, String> saved() {
        Map<String, String> m = new LinkedHashMap<String, String>();
        for (Map.Entry<String, ?> e : prefs.getAll().entrySet()) {
            if (e.getValue() instanceof String) {
                m.put(e.getKey(), (String) e.getValue());
            }
        }
        return m;
    }

    String newTrialId() {
        return String.format(Locale.ROOT, "trial-%08x", new SecureRandom().nextInt());
    }

    void shutdown() {
        companion.setListener(null);
        exec.shutdownNow();
    }

    private static String asset(Context app, String path) throws IOException {
        InputStream in = app.getAssets().open(path);
        try {
            ByteArrayOutputStream out = new ByteArrayOutputStream();
            byte[] buf = new byte[8192];
            int n;
            while ((n = in.read(buf)) > 0) {
                out.write(buf, 0, n);
            }
            return new String(out.toByteArray(), "UTF-8");
        } finally {
            in.close();
        }
    }
}
