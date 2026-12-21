// Contrôles statiques de la cible Android sur les vrais fichiers du dépôt, sans réseau ni SDK.
//   bun test ./mobile/android/tests/android.test.ts
// Les tests de comportement (contrat, navigation, reprise) sont dans tests/java, lancés par test.sh.
import { describe, expect, test } from "bun:test";
import { readdirSync, readFileSync, statSync } from "node:fs";
import { join, relative } from "node:path";

const ANDROID = join(import.meta.dir, "..");
const REPO = join(ANDROID, "..", "..");
const APP = join(ANDROID, "app");
const RES = join(APP, "res");
const JAVA = join(APP, "java");

const read = (p: string) => readFileSync(p, "utf8");

function walk(dir: string): string[] {
  const out: string[] = [];
  for (const name of readdirSync(dir)) {
    const p = join(dir, name);
    if (statSync(p).isDirectory()) out.push(...walk(p));
    else out.push(p);
  }
  return out.sort();
}

const duplicates: string[] = [];

function strings(file: string): Map<string, string> {
  const map = new Map<string, string>();
  for (const m of read(file).matchAll(/<string name="([a-z0-9_]+)">([\s\S]*?)<\/string>/g)) {
    if (map.has(m[1])) duplicates.push(`${file}:${m[1]}`);
    map.set(m[1], m[2]);
  }
  return map;
}

const placeholders = (s: string) => [...s.matchAll(/%(\d)\$s/g)].map((m) => m[1]).sort().join(",");

const manifest = read(join(APP, "AndroidManifest.xml"));
const en = strings(join(RES, "values", "strings.xml"));
const fr = strings(join(RES, "values-fr", "strings.xml"));
const javaFiles = walk(JAVA).filter((f) => f.endsWith(".java"));
const coreFiles = javaFiles.filter((f) => f.includes(join("companion", "core")));
const appFiles = javaFiles.filter((f) => f.includes(join("companion", "app")));
const layouts = walk(join(RES, "layout")).map(read).join("\n");
const msgNames = [...read(join(JAVA, "lab/inser/companion/core/Msg.java")).matchAll(/^\s{4}([A-Z0-9_]+)[,;]/gm)].map(
  (m) => m[1].toLowerCase(),
);

describe("manifeste", () => {
  test("paquet, SDK, débogage et retour prédictif", () => {
    expect(manifest).toContain('package="lab.inser.companion.dev"');
    expect(manifest).toContain('android:minSdkVersion="26"');
    expect(manifest).toContain('android:targetSdkVersion="36"');
    expect(manifest).toContain('android:enableOnBackInvokedCallback="true"');
    expect(manifest).toContain('android:allowBackup="false"');
    expect(manifest).toContain('android:dataExtractionRules="@xml/data_extraction_rules"');
    expect(manifest).toContain('android:localeConfig="@xml/locales_config"');
  });

  test("aucune permission, aucun service, une seule activité exportée", () => {
    expect(manifest).not.toContain("uses-permission");
    expect(manifest).not.toMatch(/<(service|receiver|provider)\b/);
    expect([...manifest.matchAll(/<activity\b/g)].length).toBe(1);
    expect(manifest).toContain("android.intent.category.LAUNCHER");
  });

  test("l'activité se laisse recréer et suit toutes les orientations", () => {
    expect(manifest).not.toContain("configChanges");
    expect(manifest).not.toContain("screenOrientation");
    expect(manifest).toContain('android:resizeableActivity="true"');
  });
});

describe("libellés FR et EN", () => {
  test("mêmes clés, mêmes arguments, aucun vide", () => {
    expect(duplicates).toEqual([]);
    expect(en.size).toBeGreaterThan(50);
    expect([...fr.keys()].sort()).toEqual([...en.keys()].sort());
    for (const [k, v] of en) {
      expect(v.trim().length, k).toBeGreaterThan(0);
      expect(fr.get(k)!.trim().length, k).toBeGreaterThan(0);
      expect(placeholders(fr.get(k)!), k).toBe(placeholders(v));
    }
  });

  test("chaque clé Msg du cœur a sa ressource", () => {
    expect(msgNames.length).toBeGreaterThan(50);
    for (const name of msgNames) {
      expect(en.has(name), name).toBe(true);
      expect(fr.has(name), name).toBe(true);
    }
  });

  test("ressources référencées présentes", () => {
    const refs = [...(manifest + layouts).matchAll(/@string\/([a-z0-9_]+)/g)].map((m) => m[1]);
    expect(refs.length).toBeGreaterThan(0);
    for (const r of refs) expect(en.has(r), r).toBe(true);
  });

  test("typographie : pas d'apostrophe droite, espaces insécables en français", () => {
    for (const [k, v] of [...en, ...fr]) expect(v.includes("'"), k).toBe(false);
    for (const [k, v] of fr) expect(/ [:;!?]/.test(v), k).toBe(false);
    expect([...fr.values()].join("")).toContain(" :");
  });
});

describe("mises en page", () => {
  test("aucune troncature ni hauteur fixe de texte", () => {
    for (const attr of ["ellipsize", "maxLines", "singleLine", "android:lines=", "maxHeight"]) {
      expect(layouts.includes(attr), attr).toBe(false);
    }
    const dimens = read(join(RES, "values", "dimens.xml"));
    for (const m of dimens.matchAll(/<dimen name="text_[a-z]+">([^<]+)<\/dimen>/g)) expect(m[1]).toMatch(/sp$/);
    expect(dimens).toContain('<dimen name="touch">48dp</dimen>');
  });

  test("identifiants de test stables présents", () => {
    for (const id of [
      "root", "app_bar", "nav_up", "screen_title", "screen_subtitle", "trial_bar", "trial_banner", "trial_detail", "end_trial",
      "status_bar", "status_message", "retry_button", "panes", "list_pane", "list_container", "pane_divider",
      "detail_pane", "detail_header", "detail_title", "detail_subtitle", "detail_container", "row", "row_title",
      "row_subtitle", "row_badge",
    ]) {
      expect(layouts, id).toContain(`android:id="@+id/${id}"`);
    }
  });

  test("chaque R.id, R.layout, R.bool, R.color du code existe", () => {
    const values = walk(RES).filter((f) => f.endsWith(".xml")).map(read).join("\n");
    for (const f of appFiles) {
      for (const m of read(f).matchAll(/R\.(id|layout|bool|color|string|dimen)\.([a-z0-9_]+)/g)) {
        const [, kind, name] = m;
        if (kind === "id") expect(layouts, name).toContain(`@+id/${name}"`);
        else if (kind === "layout") expect(statSync(join(RES, "layout", `${name}.xml`)).isFile()).toBe(true);
        else expect(values, `${kind}/${name}`).toContain(`<${kind} name="${name}">`);
      }
    }
  });

  test("commandes accessibles : description, cible tactile, région vivante, titres", () => {
    expect(layouts).toMatch(/ImageButton[\s\S]*?android:contentDescription="@string\/nav_up"/);
    for (const id of ["trial_detail", "end_trial", "retry_button"]) {
      expect(layouts).toMatch(new RegExp(`@\\+id/${id}"[\\s\\S]*?android:minHeight="@dimen/touch"`));
    }
    expect(layouts).toContain('android:accessibilityLiveRegion="polite"');
    expect(layouts).toContain('android:accessibilityHeading="true"');
    const activity = read(join(JAVA, "lab/inser/companion/app/MainActivity.java"));
    expect(activity).toContain("setViewIdResourceName");
    expect(activity).toContain("AccessibilityAction(AccessibilityNodeInfo.ACTION_CLICK");
    expect(activity).toContain("setAccessibilityPaneTitle");
  });

  test("thèmes clair et sombre avec les mêmes couleurs", () => {
    const names = (f: string) => [...read(f).matchAll(/<color name="([a-z_]+)">/g)].map((m) => m[1]).sort();
    const day = names(join(RES, "values", "colors.xml"));
    const night = names(join(RES, "values-night", "colors.xml"));
    expect(day.filter((n) => !n.startsWith("launcher_"))).toEqual(night);
    expect(read(join(RES, "values-night", "themes.xml"))).toContain('name="Theme.Inser"');
    expect(read(join(RES, "values-w720dp", "bools.xml"))).toContain('<bool name="two_pane">true</bool>');
  });
});

describe("code", () => {
  test("le cœur est indépendant d'Android", () => {
    expect(coreFiles.length).toBeGreaterThan(8);
    for (const f of coreFiles) expect(read(f), relative(REPO, f)).not.toMatch(/^import android\./m);
  });

  test("aucun réseau, aucune dépendance externe", () => {
    for (const f of javaFiles) {
      const src = read(f);
      for (const m of src.matchAll(/^import ([a-z]+)\./gm)) expect(["android", "java", "lab"], f).toContain(m[1]);
      for (const bad of ["java.net", "HttpURLConnection", "Socket", "WebView", "org.json"]) {
        expect(src.includes(bad), `${relative(REPO, f)} : ${bad}`).toBe(false);
      }
    }
  });

  test("le client n'envoie que des lectures", () => {
    const companion = read(join(JAVA, "lab/inser/companion/core/Companion.java"));
    const allowed = companion.match(/ALLOWED = [\s\S]*?\);/)![0];
    expect(allowed).toContain("Contract.HELLO");
    expect(allowed).not.toContain("DECIDE");
    expect(allowed).not.toContain("RECEIPT");
    const send = [...companion.matchAll(/send\(Kind2\.[A-Z]+, [a-zA-Z]+, Contract\.([A-Z_]+)/g)].map((m) => m[1]);
    expect(new Set(send)).toEqual(new Set(["HELLO", "SESSIONS", "SNAPSHOT", "EVENTS"]));
  });

  test("le fil n'est jamais écrit sur disque", () => {
    const holder = read(join(JAVA, "lab/inser/companion/app/Holder.java"));
    expect(holder).not.toMatch(/openFileOutput|FileOutputStream|SQLite/);
    const companion = read(join(JAVA, "lab/inser/companion/core/Companion.java"));
    const save = companion.match(/public Map<String, String> saveState\(\) \{[\s\S]*?\n {4}\}/)![0];
    expect(save).not.toMatch(/timeline|sessions|label|title|text/i);
  });

  test("captures réservées au build débogable", () => {
    const activity = read(join(JAVA, "lab/inser/companion/app/MainActivity.java"));
    expect(activity).toMatch(/saved == null && debuggable\(\) \? getIntent\(\)\.getStringExtra\(FIXTURE\)/);
    const fixtures = read(join(JAVA, "lab/inser/companion/core/Fixtures.java"));
    const recette = read(join(ANDROID, "RECETTE.md"));
    for (const m of fixtures.match(/NAMES = [\s\S]*?\)\);/)![0].matchAll(/"([a-z0-9-]+)"/g)) {
      expect(recette, m[1]).toContain(`\`${m[1]}\``);
    }
  });
});

describe("construction", () => {
  const build = read(join(ANDROID, "build.sh"));
  const code = build
    .split("\n")
    .filter((l) => !l.trim().startsWith("#"))
    .join("\n")
    .toLowerCase();

  test("aucune installation, aucun adb, aucune clé persistante", () => {
    for (const bad of ["adb", "install", "~/.android", "debug.keystore", "gradle", "curl", "wget", "$home/"]) {
      expect(code.includes(bad), bad).toBe(false);
    }
    expect(build).toContain('KEYSTORE="$WORK/test-key.p12"');
    expect(build).toContain("trap cleanup EXIT");
    expect(build).toContain("--ks-pass env:INSER_TEST_KS_PASS");
  });

  test("chaîne aapt2, javac, d8, zipalign, apksigner et vérification", () => {
    for (const step of [
      '"$BT/aapt2" compile', '"$BT/aapt2" link', "--min-sdk-version 26", "--target-sdk-version 36", "--debug-mode",
      '"$JAVAC" -encoding UTF-8 -source 8 -target 8', '"$BT/d8"', '"$BT/zipalign"', '"$BT/apksigner" sign',
      '"$BT/apksigner" verify', "build-tools/36.0.0", "platforms/android-36", 'JAVAC_VERSION="$("$JAVAC" -version 2>&1)"', "grep -Eq '^javac 17([.]|$)'",
    ]) {
      expect(build, step).toContain(step);
    }
  });

  test("indépendant du dossier courant, sortie privée hors dépôt", () => {
    expect(build).toContain('HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd -P)"');
    expect(build).toContain("set -euo pipefail");
    expect(build).toContain("umask 077");
    expect(build).toContain('fail "la sortie doit être hors du dépôt');
    expect(build).toContain('fail "la sortie doit être vide');
    expect(build.indexOf("outside \"$OUT\"")).toBeLessThan(build.indexOf('mkdir -- "$OUT"'));
  });

  test("contrat embarqué depuis mobile/contract/v1 sans copie divergente", () => {
    expect(build).toContain('CONTRACT_SRC="$REPO/mobile/contract/v1"');
    expect(build).toContain('cmp -s -- "$CONTRACT_SRC/$f"');
    expect(build).toContain('-A "$WORK/assets"');
    const copies = walk(ANDROID).filter((f) => f.endsWith(".json"));
    expect(copies.map((f) => relative(REPO, f))).toEqual([]);
    const holder = read(join(JAVA, "lab/inser/companion/app/Holder.java"));
    expect(holder).toContain('"contract/v1/contract.json"');
    expect(holder).toContain('"contract/v1/fixtures.json"');
    for (const f of ["contract.json", "fixtures.json", "cases.json", "timeline.json"]) {
      expect(JSON.parse(read(join(REPO, "mobile/contract/v1", f))).contract).toBe("inser.mobile/1");
    }
  });
});
