package lab.inser.companion.app;

import android.app.Activity;
import android.content.pm.ApplicationInfo;
import android.content.res.Configuration;
import android.graphics.Color;
import android.os.Build;
import android.os.Bundle;
import android.view.LayoutInflater;
import android.view.View;
import android.view.Window;
import android.view.WindowInsets;
import android.view.WindowInsetsController;
import android.view.WindowManager;
import android.view.accessibility.AccessibilityNodeInfo;
import android.widget.Button;
import android.widget.ImageButton;
import android.widget.LinearLayout;
import android.widget.TextView;

import java.util.LinkedHashMap;
import java.util.Map;

import lab.inser.companion.core.Companion;
import lab.inser.companion.core.Fixtures;
import lab.inser.companion.core.Msg;
import lab.inser.companion.core.Screen;
import lab.inser.companion.core.Text;
import lab.inser.companion.dev.R;

/**
 * Activité unique du compagnon. Elle se laisse recréer par le système (rotation, multi-fenêtre,
 * taille de police, langue) : le contrôleur passe par {@link #onRetainNonConfigurationInstance},
 * la sélection d'identifiants par le Bundle, et tout est revalidé auprès de l'hôte en lecture.
 */
public final class MainActivity extends Activity implements Companion.Listener {
    static final String STATE = "inser.companion";
    /** Extra de capture, lu seulement par un build débogable et au premier lancement. */
    static final String FIXTURE = "inser.fixture";

    private Holder holder;
    private Labels labels;
    private boolean fresh;
    private Screen.Dest shownDest;
    private Back back;

    private View root;
    private ImageButton up;
    private TextView title;
    private TextView subtitle;
    private View trialBar;
    private TextView trialBanner;
    private Button trialDetail;
    private boolean showTrialDetail;
    private Button endTrial;
    private View statusBar;
    private TextView status;
    private Button retry;
    private View listPane;
    private View divider;
    private View detailPane;
    private View detailHeader;
    private TextView detailTitle;
    private TextView detailSubtitle;
    private LinearLayout listContainer;
    private LinearLayout detailContainer;

    @Override
    protected void onCreate(Bundle saved) {
        super.onCreate(saved);
        setContentView(R.layout.activity_main);
        bind();
        edgeToEdge();
        labels = new Labels(getResources(), getPackageName());

        holder = (Holder) getLastNonConfigurationInstance();
        if (holder == null) {
            holder = Holder.create(this);
            fresh = true;
            Map<String, String> state = saved == null ? null : read(saved.getBundle(STATE));
            if (state == null || state.isEmpty()) {
                state = holder.saved();
            }
            String fixture = saved == null && debuggable() ? getIntent().getStringExtra(FIXTURE) : null;
            if (fixture != null) {
                Map<String, String> f = Fixtures.state(fixture, holder.newTrialId());
                if (f != null) {
                    state = f;
                    holder.companion.endTrial();
                }
            }
            holder.companion.restore(state);
        }
        holder.companion.setListener(this);
        back = Build.VERSION.SDK_INT >= 33 ? new Back33(this) : null;

        up.setOnClickListener(new View.OnClickListener() {
            @Override
            public void onClick(View v) {
                holder.companion.back();
            }
        });
        retry.setOnClickListener(new View.OnClickListener() {
            @Override
            public void onClick(View v) {
                holder.companion.retry();
            }
        });
        trialDetail.setOnClickListener(new View.OnClickListener() {
            @Override
            public void onClick(View v) {
                showTrialDetail = !showTrialDetail;
                renderTrial(holder.companion.screen());
            }
        });
        endTrial.setOnClickListener(new View.OnClickListener() {
            @Override
            public void onClick(View v) {
                holder.companion.endTrial();
            }
        });
        render();
    }

    @Override
    protected void onStart() {
        super.onStart();
        // Retour au premier plan ou recréation : revalider l'accès et rattraper le fil, en lecture.
        if (!fresh) {
            holder.companion.resume();
        }
        fresh = false;
    }

    @Override
    public Object onRetainNonConfigurationInstance() {
        return holder;
    }

    @Override
    protected void onSaveInstanceState(Bundle out) {
        super.onSaveInstanceState(out);
        Bundle b = new Bundle();
        for (Map.Entry<String, String> e : holder.companion.saveState().entrySet()) {
            b.putString(e.getKey(), e.getValue());
        }
        out.putBundle(STATE, b);
    }

    @Override
    protected void onDestroy() {
        holder.companion.setListener(null);
        if (back != null) {
            back.update(false);
        }
        if (!isChangingConfigurations()) {
            holder.shutdown();
        }
        super.onDestroy();
    }

    @Override
    public void onTrimMemory(int level) {
        super.onTrimMemory(level);
        if (level >= TRIM_MEMORY_UI_HIDDEN) {
            holder.companion.trimMemory();
        }
    }

    /** Android 12L et antérieurs. Au-delà, {@link Back33} reçoit le geste ou le bouton. */
    @Override
    @SuppressWarnings("deprecation")
    public void onBackPressed() {
        if (!holder.companion.back()) {
            super.onBackPressed();
        }
    }

    @Override
    public void onChange() {
        render();
    }

    // ---------- rendu ----------

    private void bind() {
        root = findViewById(R.id.root);
        up = (ImageButton) findViewById(R.id.nav_up);
        title = (TextView) findViewById(R.id.screen_title);
        subtitle = (TextView) findViewById(R.id.screen_subtitle);
        trialBar = findViewById(R.id.trial_bar);
        trialBanner = (TextView) findViewById(R.id.trial_banner);
        trialDetail = (Button) findViewById(R.id.trial_detail);
        endTrial = (Button) findViewById(R.id.end_trial);
        statusBar = findViewById(R.id.status_bar);
        status = (TextView) findViewById(R.id.status_message);
        retry = (Button) findViewById(R.id.retry_button);
        listPane = findViewById(R.id.list_pane);
        divider = findViewById(R.id.pane_divider);
        detailPane = findViewById(R.id.detail_pane);
        detailHeader = findViewById(R.id.detail_header);
        detailTitle = (TextView) findViewById(R.id.detail_title);
        detailSubtitle = (TextView) findViewById(R.id.detail_subtitle);
        listContainer = (LinearLayout) findViewById(R.id.list_container);
        detailContainer = (LinearLayout) findViewById(R.id.detail_container);
        if (Build.VERSION.SDK_INT >= 28) {
            title.setAccessibilityHeading(true);
            detailTitle.setAccessibilityHeading(true);
        }
    }

    /** En gros caractères, ne pas occuper toute la hauteur du fil avec les identifiants. */
    private void renderTrial(Screen s) {
        Configuration config = getResources().getConfiguration();
        boolean compact = config.fontScale > 1.3f
                && (config.screenWidthDp < 600 || config.screenHeightDp < 480);
        if (!compact || s.trial == null) {
            showTrialDetail = false;
        }
        trialBar.setVisibility(s.trial == null ? View.GONE : View.VISIBLE);
        trialBanner.setText(labels.get(s.trial));
        trialBanner.setVisibility(!compact || showTrialDetail ? View.VISIBLE : View.GONE);
        trialDetail.setVisibility(compact ? View.VISIBLE : View.GONE);
        trialDetail.setText(showTrialDetail ? R.string.trial_hide : R.string.trial_detail);
        endTrial.setVisibility(s.canEndTrial && !showTrialDetail ? View.VISIBLE : View.GONE);
    }

    private void render() {
        Screen s = holder.companion.screen();
        Configuration config = getResources().getConfiguration();
        boolean twoPane = getResources().getBoolean(R.bool.two_pane)
                && (config.fontScale <= 1.3f || config.screenHeightDp >= 480)
                && (s.dest == Screen.Dest.SESSIONS || s.dest == Screen.Dest.THREAD);
        boolean showList = twoPane || s.dest != Screen.Dest.THREAD;
        boolean showDetail = twoPane || s.dest == Screen.Dest.THREAD;

        Text barTitle = twoPane && s.listTitle != null ? s.listTitle : s.title;
        Text barSubtitle = twoPane && s.listTitle != null ? s.listSubtitle : s.subtitle;
        title.setText(labels.get(barTitle));
        setText(subtitle, barSubtitle);
        up.setVisibility(s.canGoBack ? View.VISIBLE : View.GONE);

        renderTrial(s);

        statusBar.setVisibility(s.status == null ? View.GONE : View.VISIBLE);
        status.setText(labels.get(s.status));
        status.setTextColor(getResources().getColor(s.error ? R.color.danger : R.color.fg_muted, getTheme()));
        retry.setVisibility(s.retry ? View.VISIBLE : View.GONE);

        listPane.setVisibility(showList ? View.VISIBLE : View.GONE);
        detailPane.setVisibility(showDetail ? View.VISIBLE : View.GONE);
        divider.setVisibility(twoPane ? View.VISIBLE : View.GONE);
        weight(listPane, twoPane ? 2f : 1f);
        weight(detailPane, twoPane ? 3f : 1f);

        if (twoPane && s.dest == Screen.Dest.THREAD) {
            detailHeader.setVisibility(View.VISIBLE);
            detailTitle.setText(labels.get(s.title));
            setText(detailSubtitle, s.subtitle);
        } else if (twoPane) {
            detailHeader.setVisibility(View.VISIBLE);
            detailTitle.setText(labels.get(Msg.DETAIL_PLACEHOLDER));
            setText(detailSubtitle, null);
        } else {
            detailHeader.setVisibility(View.GONE);
        }
        if (Build.VERSION.SDK_INT >= 28) {
            detailPane.setAccessibilityPaneTitle(detailHeader.getVisibility() == View.VISIBLE
                    ? detailTitle.getText() : title.getText());
        }

        fill(listContainer, s.list);
        fill(detailContainer, s.detail);
        if (back != null) {
            back.update(s.canGoBack);
        }
        if (shownDest != null && shownDest != s.dest) {
            // Nouvelle destination : le lecteur d'écran repart du titre.
            title.post(new Runnable() {
                @Override
                public void run() {
                    title.performAccessibilityAction(AccessibilityNodeInfo.ACTION_ACCESSIBILITY_FOCUS, null);
                }
            });
        }
        shownDest = s.dest;
    }

    private void setText(TextView v, Text t) {
        v.setVisibility(t == null ? View.GONE : View.VISIBLE);
        v.setText(labels.get(t));
    }

    private static void weight(View v, float w) {
        LinearLayout.LayoutParams p = (LinearLayout.LayoutParams) v.getLayoutParams();
        if (p.weight != w) {
            p.weight = w;
            v.setLayoutParams(p);
        }
    }

    /** Ne reconstruit que si les lignes changent : le focus du lecteur d'écran reste en place. */
    private void fill(LinearLayout container, java.util.List<Screen.Row> rows) {
        StringBuilder sig = new StringBuilder();
        for (Screen.Row r : rows) {
            sig.append(r).append(r.selected).append(r.action != null).append('\n');
        }
        String signature = sig.toString();
        if (signature.equals(container.getTag())) {
            return;
        }
        container.setTag(signature);
        container.removeAllViews();
        LayoutInflater inflater = getLayoutInflater();
        for (final Screen.Row r : rows) {
            View v = inflater.inflate(R.layout.row, container, false);
            TextView t = (TextView) v.findViewById(R.id.row_title);
            TextView st = (TextView) v.findViewById(R.id.row_subtitle);
            TextView badge = (TextView) v.findViewById(R.id.row_badge);
            t.setText(labels.get(r.title));
            setText(st, r.subtitle);
            setText(badge, r.badge);
            if (r.kind == Screen.Row.Kind.SECTION) {
                t.setTextColor(getResources().getColor(R.color.accent, getTheme()));
                if (Build.VERSION.SDK_INT >= 28) {
                    v.setAccessibilityHeading(true);
                }
            } else if (r.kind == Screen.Row.Kind.ERROR) {
                st.setTextColor(getResources().getColor(R.color.danger, getTheme()));
            }
            v.setSelected(r.selected);
            String actionLabel = null;
            if (r.action != null) {
                actionLabel = labels.get(r.action.type == Screen.Action.Type.START_TRIAL ? Msg.ACTION_START_TRIAL
                        : r.action.type == Screen.Action.Type.OPEN_HOST ? Msg.ACTION_OPEN_HOST
                                : Msg.ACTION_OPEN_SESSION);
                v.setClickable(true);
                v.setFocusable(true);
                v.setOnClickListener(new View.OnClickListener() {
                    @Override
                    public void onClick(View view) {
                        holder.companion.act(r.action);
                    }
                });
            } else if (Build.VERSION.SDK_INT >= 28) {
                v.setScreenReaderFocusable(true);
            }
            v.setAccessibilityDelegate(new RowDelegate(getPackageName() + ":id/" + r.testId, actionLabel));
            container.addView(v);
        }
    }

    /** Identifiant de test stable par ligne ({@code resource-id} d'UI Automator) et action nommée. */
    private static final class RowDelegate extends View.AccessibilityDelegate {
        private final String id;
        private final String action;

        RowDelegate(String id, String action) {
            this.id = id;
            this.action = action;
        }

        @Override
        public void onInitializeAccessibilityNodeInfo(View host, AccessibilityNodeInfo info) {
            super.onInitializeAccessibilityNodeInfo(host, info);
            info.setViewIdResourceName(id);
            if (action != null) {
                info.addAction(new AccessibilityNodeInfo.AccessibilityAction(AccessibilityNodeInfo.ACTION_CLICK,
                        action));
            }
        }
    }

    // ---------- fenêtre ----------

    @SuppressWarnings("deprecation")
    private void edgeToEdge() {
        Window w = getWindow();
        boolean night = (getResources().getConfiguration().uiMode & Configuration.UI_MODE_NIGHT_MASK)
                == Configuration.UI_MODE_NIGHT_YES;
        if (Build.VERSION.SDK_INT < 35) {
            w.setStatusBarColor(Color.TRANSPARENT);
            w.setNavigationBarColor(Color.TRANSPARENT);
        }
        if (Build.VERSION.SDK_INT >= 28) {
            WindowManager.LayoutParams a = w.getAttributes();
            a.layoutInDisplayCutoutMode = WindowManager.LayoutParams.LAYOUT_IN_DISPLAY_CUTOUT_MODE_SHORT_EDGES;
            w.setAttributes(a);
        }
        if (Build.VERSION.SDK_INT >= 30) {
            w.setDecorFitsSystemWindows(false);
            WindowInsetsController c = w.getInsetsController();
            if (c != null) {
                int mask = WindowInsetsController.APPEARANCE_LIGHT_STATUS_BARS
                        | WindowInsetsController.APPEARANCE_LIGHT_NAVIGATION_BARS;
                c.setSystemBarsAppearance(night ? 0 : mask, mask);
            }
        } else {
            int flags = View.SYSTEM_UI_FLAG_LAYOUT_STABLE | View.SYSTEM_UI_FLAG_LAYOUT_FULLSCREEN
                    | View.SYSTEM_UI_FLAG_LAYOUT_HIDE_NAVIGATION;
            if (!night) {
                flags |= View.SYSTEM_UI_FLAG_LIGHT_STATUS_BAR | View.SYSTEM_UI_FLAG_LIGHT_NAVIGATION_BAR;
            }
            w.getDecorView().setSystemUiVisibility(flags);
        }
        root.setOnApplyWindowInsetsListener(new View.OnApplyWindowInsetsListener() {
            @Override
            public WindowInsets onApplyWindowInsets(View v, WindowInsets insets) {
                if (Build.VERSION.SDK_INT >= 30) {
                    android.graphics.Insets i = insets.getInsets(WindowInsets.Type.systemBars()
                            | WindowInsets.Type.displayCutout() | WindowInsets.Type.ime());
                    v.setPadding(i.left, i.top, i.right, i.bottom);
                    return WindowInsets.CONSUMED;
                }
                v.setPadding(insets.getSystemWindowInsetLeft(), insets.getSystemWindowInsetTop(),
                        insets.getSystemWindowInsetRight(), insets.getSystemWindowInsetBottom());
                return insets.consumeSystemWindowInsets();
            }
        });
        root.requestApplyInsets();
    }

    // ---------- retour système ----------

    private interface Back {
        void update(boolean handle);
    }

    /**
     * Android 13 et suivants : le rappel n'est inscrit que lorsqu'une destination précède. À la
     * racine, le système garde le geste prédictif de retour à l'accueil.
     */
    private static final class Back33 implements Back {
        private final MainActivity activity;
        private final android.window.OnBackInvokedCallback callback;
        private boolean registered;

        Back33(MainActivity a) {
            activity = a;
            callback = new android.window.OnBackInvokedCallback() {
                @Override
                public void onBackInvoked() {
                    activity.holder.companion.back();
                }
            };
        }

        @Override
        public void update(boolean handle) {
            if (handle == registered) {
                return;
            }
            if (handle) {
                activity.getOnBackInvokedDispatcher().registerOnBackInvokedCallback(
                        android.window.OnBackInvokedDispatcher.PRIORITY_DEFAULT, callback);
            } else {
                activity.getOnBackInvokedDispatcher().unregisterOnBackInvokedCallback(callback);
            }
            registered = handle;
        }
    }

    // ---------- état ----------

    private static Map<String, String> read(Bundle b) {
        Map<String, String> m = new LinkedHashMap<String, String>();
        if (b == null) {
            return m;
        }
        for (String k : b.keySet()) {
            String v = b.getString(k);
            if (v != null) {
                m.put(k, v);
            }
        }
        return m;
    }

    private boolean debuggable() {
        return (getApplicationInfo().flags & ApplicationInfo.FLAG_DEBUGGABLE) != 0;
    }
}
