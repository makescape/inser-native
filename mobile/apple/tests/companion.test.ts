// Contrôles statiques du client Apple sur les vrais fichiers du dépôt (sans Xcode ni réseau) :
// bun test ./mobile/apple/tests/companion.test.ts
import { describe, expect, test } from "bun:test";
import { readdirSync, readFileSync, statSync } from "node:fs";
import { join, relative, sep } from "node:path";

const apple = join(import.meta.dir, "..");
const contractDir = join(apple, "..", "contract", "v1");
const project = readFileSync(join(apple, "InserCompanion.xcodeproj", "project.pbxproj"), "utf8");
const scheme = readFileSync(
  join(apple, "InserCompanion.xcodeproj", "xcshareddata", "xcschemes", "InserCompanion.xcscheme"),
  "utf8",
);

function walk(dir: string): string[] {
  return readdirSync(dir).flatMap((name) => {
    const path = join(dir, name);
    return statSync(path).isDirectory() ? walk(path) : [path];
  });
}

const files = walk(apple);
const swift = (root: string) =>
  files.filter((path) => path.startsWith(join(apple, root) + sep) && path.endsWith(".swift"));
const appSwift = swift("InserCompanion");
const read = (path: string) => readFileSync(path, "utf8");
const appSource = appSwift.map(read).join("\n");

describe("projet Xcode", () => {
  test("identifiants d'objets bien formés et tous définis", () => {
    const defined = new Set([...project.matchAll(/^\t\t([0-9A-F]{24}) (?:\/\*.*?\*\/ )?= \{/gm)].map((m) => m[1]));
    expect(defined.size).toBeGreaterThan(30);
    const referenced = new Set([...project.matchAll(/\b([0-9A-F]{24})\b/g)].map((m) => m[1]));
    for (const id of referenced) expect(defined.has(id)).toBe(true);
    for (const id of defined) expect(id).toMatch(/^[0-9A-F]{24}$/);
    const root = project.match(/rootObject = ([0-9A-F]{24})/)?.[1];
    expect(root && defined.has(root)).toBe(true);
    expect((project.match(/\{/g) ?? []).length).toBe((project.match(/\}/g) ?? []).length);
    expect((project.match(/\(/g) ?? []).length).toBe((project.match(/\)/g) ?? []).length);
  });

  test("cible universelle iOS 17, identifiant de développement, aucun compte ni dépendance", () => {
    expect(project).toContain("objectVersion = 77;");
    expect(project.match(/PRODUCT_BUNDLE_IDENTIFIER = lab\.inser\.companion\.dev;/g)?.length).toBe(2);
    expect(project.match(/IPHONEOS_DEPLOYMENT_TARGET = 17\.0;/g)?.length).toBe(2);
    expect(project.match(/TARGETED_DEVICE_FAMILY = "1,2";/g)?.length).toBe(6);
    expect(project).not.toMatch(/DEVELOPMENT_TEAM = (?!"")/);
    expect(project).not.toMatch(/XCRemoteSwiftPackageReference|XCLocalSwiftPackageReference|XCSwiftPackageProductDependency/);
    expect(project).not.toMatch(/PROVISIONING_PROFILE|CODE_SIGN_IDENTITY = "Apple|iPhone Distribution/);
    expect(project).toContain('INFOPLIST_FILE = Config/Info.plist;');
    expect(read(join(apple, "Config", "Info.plist"))).toContain("<key>UIApplicationSupportsMultipleScenes</key>\n\t\t<false/>");
  });

  test("le contrat v1 est une référence de dossier copiée à la construction, jamais une copie", () => {
    expect(project).toMatch(/\{isa = PBXFileReference; lastKnownFileType = folder; name = v1; path = "\.\.\/contract\/v1"; sourceTree = SOURCE_ROOT; \}/);
    const resources = project.match(/75A0000000000000000000E3 \/\* Resources \*\/ = \{[\s\S]*?\};/)?.[0] ?? "";
    expect(resources).toContain("v1 in Resources");
    const json = files.filter((path) => path.endsWith(".json") && !path.includes(".xcassets"));
    expect(json.map((path) => relative(apple, path))).toEqual([]);
    for (const name of ["contract.json", "fixtures.json", "cases.json", "timeline.json"]) {
      expect(JSON.parse(read(join(contractDir, name))).contract).toBe("inser.mobile/1");
    }
  });

  test("schéma partagé : application, tests unitaires et tests d'interface", () => {
    for (const id of ["75A0000000000000000000D1", "75A0000000000000000000D2", "75A0000000000000000000D3"]) {
      expect(scheme).toContain(`BlueprintIdentifier = "${id}"`);
      expect(project).toContain(`${id} /* `);
    }
    expect(scheme).toContain('BuildableName = "InserCompanion.app"');
  });
});

describe("contrat côté Swift", () => {
  const contract = JSON.parse(read(join(contractDir, "contract.json")));
  const source = read(join(apple, "InserCompanion", "Core", "Contract", "Contract.swift"));

  test("capacités, méthodes et codes d'erreur repris à l'identique", () => {
    for (const capability of contract.capabilities) expect(source).toContain(`"${capability}"`);
    for (const method of Object.keys(contract.methods)) expect(source).toContain(`"${method}"`);
    for (const code of Object.keys(contract.errors)) expect(source).toContain(`"${code}"`);
    expect(source).toContain('static let version = "inser.mobile/1"');
  });

  test("les sources de l'application ne recopient aucune donnée des fixtures", () => {
    for (const word of ["témoin", "cerise", "pomme", "prune", "réservé", "proj-2", "ses-9", "req-9", "acct-alpha", "Atelier"]) {
      expect(appSource.includes(word)).toBe(false);
    }
  });

  test("aucune écriture ni réseau dans le client", () => {
    expect(appSource).not.toMatch(/URLSession|NWConnection|URLRequest|Network\b/);
    const store = read(join(apple, "InserCompanion", "Core", "Store", "CompanionStore.swift"));
    expect(store).not.toContain("Method.decide");
    expect(store).not.toContain("Method.receipt");
  });
});

describe("libellés FR et EN", () => {
  const catalog = JSON.parse(read(join(apple, "InserCompanion", "Resources", "Localizable.xcstrings")));
  const keys = new Set<string>();
  for (const match of appSource.matchAll(/\btr(?:Format)?\("([^"]+)"/g)) keys.add(match[1]);
  const placeholders = (value: string) =>
    [...value.matchAll(/%(?:(\d+)\$)?(@|lld|d)/g)].map((m, i) => `${m[1] ?? i + 1}:${m[2]}`).sort();

  test("chaque clé utilisée existe en anglais et en français", () => {
    expect(keys.size).toBeGreaterThan(80);
    expect(catalog.sourceLanguage).toBe("en");
    for (const key of keys) {
      const entry = catalog.strings[key];
      expect(entry, key).toBeDefined();
      for (const language of ["en", "fr"]) {
        const unit = entry.localizations[language]?.stringUnit;
        expect(unit?.state, `${key} ${language}`).toBe("translated");
        expect(unit?.value.trim().length, `${key} ${language}`).toBeGreaterThan(0);
      }
      expect(placeholders(entry.localizations.fr.stringUnit.value), key).toEqual(
        placeholders(entry.localizations.en.stringUnit.value),
      );
    }
  });

  test("aucune clé morte dans le catalogue", () => {
    for (const key of Object.keys(catalog.strings)) expect(keys.has(key), key).toBe(true);
  });
});

describe("accessibilité", () => {
  const uiTests = swift("InserCompanionUITests").map(read).join("\n");
  const prefixes = [
    "pairing.state", "pairing.title", "pairing.trial.open", "pairing.profile.", "host.row.", "session.row.",
    "sessions.header", "sessions.failure", "thread.header", "thread.requests", "thread.events.title", "thread.event.",
    "trial.badge", "trial.menu", "notice",
  ];

  test("les identifiants utilisés par les tests d'interface existent dans l'application", () => {
    for (const prefix of prefixes) {
      expect(uiTests.includes(`"${prefix}`) || prefix === "trial.badge" || prefix === "trial.menu" || prefix === "notice").toBe(true);
      expect(appSource.includes(`"${prefix}`), prefix).toBe(true);
    }
  });

  test("aucune taille de police fixe ni troncature imposée", () => {
    expect(appSource).not.toMatch(/\.font\(\.system\(size:/);
    expect(appSource).not.toMatch(/\.lineLimit\(1\)/);
    expect(appSource).not.toMatch(/minimumScaleFactor/);
  });
});
