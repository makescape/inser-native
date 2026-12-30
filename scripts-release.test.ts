// `bun test ./scripts-release.test.ts` : les règles des catalogues de l'app, `promote` de bout en bout
// contre un double de R2 et le dépôt historique local, et `verify --local`.
// S'y ajoutent la signature de distribution (configuration, sorties de codesign, spctl et notarytool,
// archive ad hoc refusée), les avis embarqués, la reprise du tag annoté et le plan de la release ;
// l'instantané vérifié et la copie privée envoyée, les contrôles hors ligne à blanc, la reprise et le
// journal de notarisation, l'envoi d'issue inconnue jamais refait (marqueur, rapprochement), le reçu archivé seulement s'il est celui de l'archive, une seule build à
// la fois (processus concurrents, build tuée), le worktree de build jamais nettoyé de force, la fraîcheur des
// catalogues servis (origine, CDN, délais demandés, contre un double de GitHub). Les outils d'Apple y sont
// remplacés par de faux scripts (`withFakeTools`) : rien ne part chez Apple ni chez GitHub.
import { afterAll, describe, expect, setDefaultTimeout, test } from 'bun:test'
import { createHash, generateKeyPairSync, sign, type KeyObject } from 'node:crypto'
import { chmodSync, copyFileSync, existsSync, mkdirSync, mkdtempSync, readdirSync, readFileSync, realpathSync, rmSync, symlinkSync, writeFileSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { basename, dirname, join } from 'node:path'
import {
  CATALOG_LIMIT,
  CHANNELS,
  KEPT_VERSIONS,
  NOT_BUNDLED,
  NOTICES,
  RELEASES,
  ORIGIN_HEADERS,
  archiveName,
  archiveReceipt,
  checkPin,
  awaitServed,
  catalogBody,
  withCatalogBackoff,
  catalogAddresses,
  readPublished,
  requestedDelay,
  servedSentence,
  servedState,
  type Get,
  type Reply,
  BUNDLE_ICON,
  bundleVersion,
  cachedArchive,
  cachedExpectation,
  cacheServes,
  checkArchive,
  checkAssessment,
  checkDownloaded,
  checkEntry,
  checkNotices,
  checkSignature,
  citedLicenses,
  compare,
  cutUtf8,
  expectedNotices,
  icnsDigest,
  legacyApp,
  lockOutputs,
  merge,
  nextDevVersion,
  notarizationVerdict,
  notarize,
  notesOf,
  outstandingNotarization,
  outputsOf,
  parseRemoteTag,
  pendingNotarization,
  prepareBundle,
  prepareTree,
  pushTag,
  readCatalog,
  readLockVersion,
  readTomlVersion,
  reconcileSubmission,
  refuseNotNewer,
  refuseRemoteTag,
  refuseTags,
  releaseBody,
  destinations,
  forDestination,
  missingEntries,
  dmgFromPage,
  dmgName,
  buildDmg,
  checkDmg,
  verifyDmg,
  releasePlan,
  remoteTag,
  selectAndStage,
  signCatalog,
  signingFrom,
  stageAsset,
  unsettledSubmission,
  writeTomlVersion,
  type Entry,
} from './scripts-release'

const scratch = mkdtempSync(join(tmpdir(), 'inser-release-test-'))
afterAll(() => rmSync(scratch, { recursive: true, force: true }))

/**
 * US50 · l'échéance de chaque test de ce fichier. Une trentaine de tests lancent des processus réels
 * en série : `scripts-release.ts` dans un sous-processus Bun, `git` (dépôt nu local, clone, commit,
 * envoi), `codesign`, `tar`, de faux outils d'Apple. « promote » en enchaîne une quinzaine, dont
 * trois sous-processus qui clonent puis envoient eux-mêmes, soit une quarantaine d'`exec` : 0,1 à
 * 0,3 s sur un poste calme, plus de 5 s (l'échéance par défaut de Bun) sous compilation parallèle.
 * À l'échéance, Bun tue le lancement en cours (« killed 1 dangling process ») et le test échoue sur
 * la sortie tronquée (« promue » absent) : conséquence du délai, pas un autre défaut. 60 s ne
 * sépare que lent de bloqué. Les tests qui portent sur une durée la vérifient eux-mêmes.
 */
const PROCESS_TIMEOUT_MS = 60_000
setDefaultTimeout(PROCESS_TIMEOUT_MS)

// Git des tests : sans configuration de l'utilisateur (ni signature de tag, ni crochets), et
// seulement des dépôts locaux (`file`), jamais un dépôt distant.
const emptyConfig = join(scratch, 'gitconfig')
writeFileSync(emptyConfig, '')
process.env.GIT_CONFIG_GLOBAL = emptyConfig
process.env.GIT_CONFIG_NOSYSTEM = '1'
process.env.GIT_ALLOW_PROTOCOL = 'file'
process.env.GIT_AUTHOR_NAME = 'test'
process.env.GIT_AUTHOR_EMAIL = 'test@example.invalid'
process.env.GIT_COMMITTER_NAME = 'test'
process.env.GIT_COMMITTER_EMAIL = 'test@example.invalid'

const MAC = 'aarch64-apple-darwin'

function keyPair(): { privateKey: KeyObject; publicKey: KeyObject; pem: string; publicPem: string } {
  const { privateKey, publicKey } = generateKeyPairSync('ed25519')
  return {
    privateKey,
    publicKey,
    pem: privateKey.export({ format: 'pem', type: 'pkcs8' }).toString(),
    publicPem: publicKey.export({ format: 'pem', type: 'spki' }).toString(),
  }
}

function entry(version: string, target = MAC, extra: Partial<Entry> = {}): Entry {
  return {
    version,
    build: `${version}+abcdef0`,
    target,
    size: 1000,
    sha256: 'a'.repeat(64),
    url: `${RELEASES}v${version}/${archiveName(target)}`,
    ...extra,
  }
}

describe('règles des catalogues', () => {
  test('la page de version publique contient le guide embarqué, la cible et les données de vérification', () => {
    const guide = readFileSync(join(import.meta.dir, 'GETTING_STARTED.md'), 'utf8')
    const notes = notesOf(readFileSync(join(import.meta.dir, 'docs/releases/0.1.3.txt'), 'utf8').split('\n'))
    const item = entry('0.1.3', MAC, { notes })
    const body = releaseBody(item, guide)
    for (const word of [MAC, item.url, item.build, item.sha256, guide.trim(), ...notes]) expect(body).toContain(word)
    for (const word of ['Apple silicon', 'puce Apple', 'Codex', 'subscription', 'abonnement', 'inser-native/issues/new']) {
      expect(guide).toContain(word)
    }
    expect(NOTICES['GETTING_STARTED.md']).toBe('GETTING_STARTED.md')
    expect(() => releaseBody(item, ' ')).toThrow('GETTING_STARTED.md')
  })

  test('les versions se comparent en nombres', () => {
    expect(compare('0.2.10', '0.2.9')).toBeGreaterThan(0)
    expect(compare('1.0.0', '1.0.0')).toBe(0)
    expect(() => compare('1.0', '1.0.0')).toThrow()
  })

  test('les notes gardent 20 sujets, chacun coupé à 200 octets sur un caractère entier', () => {
    const subjects = Array.from({ length: 25 }, (_, at) => `inser natif : changement ${at}`)
    expect(notesOf(['', ...subjects])).toEqual(subjects.slice(0, 20))
    expect(notesOf([`${'a'.repeat(199)}é et la suite`])).toEqual(['a'.repeat(199)])
    expect(Buffer.byteLength(cutUtf8('ééé', 5))).toBe(4)
  })

  test("une entrée que l'app écarterait est refusée", () => {
    expect(() => checkEntry(entry('0.1.0', MAC, { notes: ['a'], publishedAt: '2026-12-06T10:00:00Z' }))).not.toThrow()
    expect(() => checkEntry(entry('0.1.0', MAC, { build: '0.1.0+abcdef0.dirty' }))).toThrow('build')
    expect(() => checkEntry(entry('0.1.0', MAC, { build: '0.0.9+abcdef0' }))).toThrow('build')
    expect(() => checkEntry(entry('0.1.0', MAC, { url: 'https://example.com/inser.tar.gz' }))).toThrow('adresse')
    expect(() => checkEntry(entry('0.1.0', MAC, { url: `${RELEASES}v0.1.0/termorcharness-${MAC}.tar.gz` }))).toThrow('adresse')
    expect(() => checkEntry(entry('0.1.0', MAC, { size: 0 }))).toThrow('taille')
    expect(() => checkEntry(entry('0.1.0', MAC, { notes: ['é'.repeat(101)] }))).toThrow('200 octets')
    expect(() => checkEntry(entry('0.1.0-beta'))).toThrow('x.y.z')
  })

  test('un catalogue signé ne se relit que intact, avec sa clé, et pour inser', () => {
    const own = keyPair()
    const other = keyPair()
    const file = signCatalog([entry('0.1.0')], own.privateKey)
    const envelope = JSON.parse(file)
    expect(JSON.parse(envelope.catalog)).toEqual({ schema: 1, product: 'inser', releases: [entry('0.1.0')] })
    expect(Object.keys(JSON.parse(envelope.catalog))).toEqual(['schema', 'product', 'releases'])
    expect(readCatalog(file, own.publicKey, 'c')).toEqual([entry('0.1.0')])
    expect(() => readCatalog(file, other.publicKey, 'c')).toThrow('signature invalide')
    const tampered = { ...envelope, catalog: envelope.catalog.replace('0.1.0', '0.1.1') }
    expect(() => readCatalog(JSON.stringify(tampered), own.publicKey, 'c')).toThrow('signature invalide')
    // Un catalogue du harness, même bien signé, n'est pas un catalogue de l'app.
    const harness = JSON.stringify({ schema: 1, releases: [] })
    const foreign = JSON.stringify({ catalog: harness, signature: sign(null, Buffer.from(harness), own.privateKey).toString('hex') })
    expect(() => readCatalog(foreign, own.publicKey, 'c')).toThrow('format de catalogue inconnu')
    expect(() => readCatalog(' '.repeat(CATALOG_LIMIT + 1), own.publicKey, 'c')).toThrow('octets')
    expect(() => readCatalog('{}', own.publicKey, 'c')).toThrow('enveloppe')
  })

  test('une version qui ne dépasse pas la plus récente du canal pour sa cible est refusée', () => {
    const channel = [entry('0.1.2'), entry('0.1.3', 'x86_64-apple-darwin')]
    expect(() => refuseNotNewer(channel, [entry('0.1.2')], 'c')).toThrow('pas plus récente')
    expect(() => refuseNotNewer(channel, [entry('0.1.1')], 'c')).toThrow('pas plus récente')
    expect(() => refuseNotNewer(channel, [entry('0.1.3')], 'c')).not.toThrow()
    expect(() => refuseNotNewer([], [entry('0.0.1')], 'c')).not.toThrow()
  })

  test('un canal garde ses 8 versions les plus récentes, la plus récente en tête', () => {
    const { privateKey } = keyPair()
    const channel = Array.from({ length: 10 }, (_, at) => entry(`0.1.${at}`))
    const { releases, dropped } = merge(channel, [entry('0.2.0')], privateKey)
    expect(releases.length).toBe(KEPT_VERSIONS)
    expect(releases[0]!.version).toBe('0.2.0')
    expect(releases.at(-1)!.version).toBe('0.1.3')
    expect(dropped).toEqual(['0.1.2', '0.1.1', '0.1.0'])
  })

  test('un canal de plus de 64 Kio perd ses versions les plus anciennes, jamais la nouvelle', () => {
    const { privateKey } = keyPair()
    const notes = Array.from({ length: 20 }, () => 'n'.repeat(200))
    const targets = Array.from({ length: 4 }, (_, at) => `cible-${at}`)
    const heavy = (version: string) => targets.map(target => entry(version, target, { notes }))
    const { file, releases, dropped } = merge(['0.1.0', '0.1.1', '0.1.2'].flatMap(heavy), heavy('0.2.0'), privateKey)
    expect(Buffer.byteLength(file)).toBeLessThanOrEqual(CATALOG_LIMIT)
    expect(releases[0]!.version).toBe('0.2.0')
    expect(dropped[0]).toBe('0.1.0')
    expect(() => merge([], Array.from({ length: 4 }, () => heavy('0.3.0')).flat().map((e, at) => ({ ...e, target: `t${at}` })), privateKey)).toThrow('octets')
  })
})

describe('versions du dépôt', () => {
  test('incrémente uniquement le dernier nombre de la série commune, sur un à trois chiffres', () => {
    expect(nextDevVersion('0.1.5')).toBe('0.1.6')
    expect(nextDevVersion('0.1.9')).toBe('0.1.10')
    expect(nextDevVersion('0.1.99')).toBe('0.1.100')
    expect(nextDevVersion('0.1.998')).toBe('0.1.999')
    expect(() => nextDevVersion('0.1.999')).toThrow('dernière version')
    for (const other of ['0.0.2', '0.1.4', '0.1.05', '0.1.5+dev', '0.1.1000', '0.2.5', '1.1.5', '']) {
      expect(() => nextDevVersion(other)).toThrow('bump dev')
    }
  })

  test('l’épingle d’Orcharness porte le numéro de la version publiée', () => {
    const source = (build: string) => `/// Page.\npub const KERNEL_BUILD: &str = "${build}";\n`
    expect(() => checkPin('0.1.5', source('0.1.5+abcdef0'))).not.toThrow()
    for (const other of ['0.0.2+0c89134', '0.1.50+abcdef0', '0.1.5', '0.1.5+dev']) {
      expect(() => checkPin('0.1.5', source(other))).toThrow('0.1.5 attendu')
    }
    // Le motif suit le vrai fichier : une constante renommée ne doit pas passer inaperçue.
    const real = readFileSync(join(import.meta.dir, 'crates/inser-core/src/harness/package.rs'), 'utf8')
    expect(() => checkPin('9.9.9', real)).toThrow(/^Orcharness \d+\.\d+\.\d+ est épinglé/)
  })

  const cargo = '[workspace]\nmembers = ["crates/*"]\n\n[workspace.package]\nedition = "2024"\nversion = "0.1.0"\n\n[workspace.dependencies]\nserde = { version = "1" }\n'
  const packager = 'name = "inser"\nversion = "0.1.0"\nidentifier = "dev.inser.app"\n\n[macos]\nversion = "pas celle-ci"\n'

  test('bump dev à blanc et en cas de versions discordantes laisse les trois fichiers intacts', () => {
    const cwd = mkdtempSync(join(scratch, 'dev-'))
    mkdirSync(join(cwd, 'packaging'))
    copyFileSync(join(import.meta.dir, 'scripts-release.ts'), join(cwd, 'scripts-release.ts'))
    const files = ['Cargo.toml', 'packaging/Packager.toml', 'Cargo.lock']
    const contents = () => files.map(path => readFileSync(join(cwd, path), 'utf8'))
    const run = (...args: string[]) => Bun.spawnSync([process.execPath, 'scripts-release.ts', 'bump', 'dev', ...args], { cwd, stderr: 'pipe' })
    writeFileSync(join(cwd, 'Cargo.toml'), cargo.replace('0.1.0', '0.1.99'))
    writeFileSync(join(cwd, 'packaging/Packager.toml'), packager.replace('0.1.0', '0.1.99'))
    writeFileSync(join(cwd, 'Cargo.lock'), '[[package]]\nname = "inser-app"\nversion = "0.1.99"\n')
    const before = contents()
    const preview = run('--dry-run')
    expect(preview.exitCode).toBe(0)
    expect(preview.stderr.toString()).toContain('0.1.100+dev')
    expect(contents()).toEqual(before)
    writeFileSync(join(cwd, 'Cargo.lock'), '[[package]]\nname = "inser-app"\nversion = "0.1.98"\n')
    const mismatch = contents()
    const result = run()
    expect(result.exitCode).toBe(1)
    expect(result.stderr.toString()).toContain('versions discordantes')
    expect(contents()).toEqual(mismatch)
  })

  test('bump dev refuse un membre figé et préserve le reste du verrou sur un vrai workspace', () => {
    const cwd = mkdtempSync(join(scratch, 'dev-lock-'))
    mkdirSync(join(cwd, 'packaging'))
    copyFileSync(join(import.meta.dir, 'scripts-release.ts'), join(cwd, 'scripts-release.ts'))
    const run = (...args: string[]) => Bun.spawnSync([process.execPath, 'scripts-release.ts', 'bump', ...args], { cwd })
    const files = ['Cargo.toml', 'packaging/Packager.toml', 'Cargo.lock']
    const contents = () => files.map(path => readFileSync(join(cwd, path), 'utf8'))
    writeFileSync(join(cwd, 'Cargo.toml'), cargo.replace('0.1.0', '0.1.99'))
    writeFileSync(join(cwd, 'packaging/Packager.toml'), packager.replace('0.1.0', '0.1.99'))
    for (const name of ['inser-app', 'inser-core']) {
      mkdirSync(join(cwd, 'crates', name, 'src'), { recursive: true })
      writeFileSync(join(cwd, 'crates', name, 'src/lib.rs'), '')
      writeFileSync(join(cwd, 'crates', name, 'Cargo.toml'), '[package]\nname = "' + name + '"\nversion.workspace = true\n')
    }
    expect(Bun.spawnSync(['cargo', 'generate-lockfile', '--offline'], { cwd }).exitCode).toBe(0)
    const before = contents()
    const member = join(cwd, 'crates/inser-core/Cargo.toml')
    const manifest = readFileSync(member, 'utf8')
    writeFileSync(member, manifest.replace('version.workspace = true', 'version = "0.1.99"'))
    expect(run('dev').exitCode).toBe(1)
    expect(contents()).toEqual(before)
    writeFileSync(member, manifest)
    for (const invalid of ['0.0.3', '0.1.4', '0.1.05', '0.1.1000']) {
      expect(run(invalid).exitCode).toBe(1)
      expect(contents()).toEqual(before)
    }
    expect(run('dev').exitCode).toBe(0)
    expect(contents()).toEqual(before.map(text => text.replaceAll('0.1.99', '0.1.100')))
    expect(Bun.spawnSync(['cargo', 'metadata', '--offline', '--locked', '--format-version', '1'], { cwd }).exitCode).toBe(0)
  })

  test('l’ancienne série locale ne peut être ni publiée ni promue, même à blanc', () => {
    const cwd = mkdtempSync(join(scratch, 'dev-refuse-'))
    copyFileSync(join(import.meta.dir, 'scripts-release.ts'), join(cwd, 'scripts-release.ts'))
    for (const action of ['publish', 'promote']) {
      const result = Bun.spawnSync([process.execPath, 'scripts-release.ts', action, 'v0.0.1', '--dry-run'], {
        cwd, env: { ...process.env, INSER_RELEASE_KEY: join(cwd, 'absente') },
      })
      expect(result.exitCode).toBe(1)
      expect(result.stderr.toString()).toContain('hors catalogue')
    }
  })

  test('lit et écrit la version du workspace et celle du Packager, rien d’autre', () => {
    expect(readTomlVersion(cargo, 'workspace.package')).toBe('0.1.0')
    expect(readTomlVersion(packager, '')).toBe('0.1.0')
    const bumped = writeTomlVersion(cargo, 'workspace.package', '0.2.0')
    expect(readTomlVersion(bumped, 'workspace.package')).toBe('0.2.0')
    expect(bumped).toContain('serde = { version = "1" }')
    const bumpedPackager = writeTomlVersion(packager, '', '0.2.0')
    expect(readTomlVersion(bumpedPackager, '')).toBe('0.2.0')
    expect(bumpedPackager).toContain('version = "pas celle-ci"')
    expect(() => writeTomlVersion('[package]\nname = "x"\n', 'workspace.package', '0.2.0')).toThrow('introuvable')
  })

  test('lit la version d’inser-app dans Cargo.lock', () => {
    expect(readLockVersion('[[package]]\nname = "inser-agents"\nversion = "9.9.9"\n\n[[package]]\nname = "inser-app"\nversion = "0.1.0"\n')).toBe('0.1.0')
    expect(readLockVersion('[[package]]\nname = "autre"\nversion = "1.0.0"\n')).toBeUndefined()
  })
})

const identity = {
  ...process.env,
  GIT_AUTHOR_NAME: 'test',
  GIT_AUTHOR_EMAIL: 'test@example.invalid',
  GIT_COMMITTER_NAME: 'test',
  GIT_COMMITTER_EMAIL: 'test@example.invalid',
}
const own = keyPair()
const keyFile = join(scratch, 'key.pem')
const publicFile = join(scratch, 'public.pem')
writeFileSync(keyFile, own.pem, { mode: 0o600 })
writeFileSync(publicFile, own.publicPem)
const releaseDir = join(scratch, 'target-release')

// Seuls le faux bunx et le fetch préchargé ont accès à ce dossier temporaire.
const preload = join(scratch, 'offline.ts')
writeFileSync(preload, `
import * as fs from 'node:fs'
// Avancer l'horloge du seul sous-processus de publication, sans attendre le cache.
const delays = process.env.FAKE_DELAYS?.split(',') ?? []
if (delays.length) {
  let now = Date.now()
  Date.now = () => now
  globalThis.setTimeout = (done, ms) => {
    fs.appendFileSync(process.env.FAKE_CALLS, 'pause ' + ms + '\\n')
    now += ms
    queueMicrotask(done)
  }
}
globalThis.fetch = async (url, options) => {
  const { FAKE_R2: dir, FAKE_CALLS: log, DRY, CORRUPT, FAKE_DMG } = process.env
  fs.appendFileSync(log, 'GET ' + url + '\\n')
  if (DRY) throw Error('réseau à blanc')
  if (url === 'https://api.github.com/repos/makescape/inser-native/releases/tags/v0.1.2') {
    return Response.json({ body: fs.readFileSync(FAKE_DMG + '/makescape/inser-native/page','utf8'), assets: [] })
  }
  if (url.startsWith('https://github.com/makescape/inser-releases/releases/download/')) {
    return new Response(fs.readFileSync(FAKE_DMG + '/makescape/inser-releases/' + url.split('/').pop()))
  }
  if (url.startsWith('https://api.github.com/repos/makescape/inser-releases/contents/') ||
      url.startsWith('https://raw.githubusercontent.com/makescape/inser-releases/main/')) {
    const name = url.split('/').pop().split('?')[0]
    const result = Bun.spawnSync(['git', 'show', 'main:' + name], { cwd: process.env.INSER_LEGACY_RELEASES_GIT })
    return result.exitCode ? new Response(null, { status: 404 }) : new Response(result.stdout)
  }
  const base = 'https://inser-releases.pulseview.app/'
  if (!url.startsWith(base)) throw Error('adresse inconnue ' + url)
  const key = url.slice(base.length)
  if (key.endsWith('.json') && options.headers?.['Cache-Control'] !== 'no-cache') throw Error('catalogue sans no-cache')
  if (key === process.env.DELAYED_KEY && delays.length) {
    const delay = delays.shift()
    if (delay === 'network') throw Error('connexion interrompue')
    return new Response(null, { status: 404, headers: { age: delay, 'cf-cache-status': 'HIT' } })
  }
  if (!fs.existsSync(dir + '/' + key)) return new Response(null, { status: 404 })
  const bytes = fs.readFileSync(dir + '/' + key)
  if (CORRUPT === key && key.endsWith('.json')) {
    return Response.json({ ...JSON.parse(bytes.toString()), signature: '0'.repeat(128) })
  }
  if (CORRUPT === key) bytes[0] ^= 1
  return new Response(bytes)
}
`)

function bucket(files: Record<string, string> = {}) {
  const dir = mkdtempSync(join(scratch, 'r2-'))
  const log = join(dir, 'calls')
  writeFileSync(log, '')
  for (const [name, text] of Object.entries(files)) writeFileSync(join(dir, name), text)
  writeFileSync(join(dir, 'bunx'), `#!/bin/sh
set -eu
echo "$*" >> "$FAKE_CALLS"
pwd -P >> "$FAKE_R2/cwd"
[ "$1" = wrangler ] && [ -z "\${DRY:-}" ] || exit 99
if [ "$2" = whoami ]; then
  if [ -n "\${LOGGED_OUT:-}" ]; then echo 'You are not authenticated.'; else echo 'You are logged in with an OAuth Token'; fi
  exit 0
fi
[ "$2 $3" = "r2 object" ] && [ "$6" = --file ] || exit 98
case "$7" in /*) ;; *) exit 94;; esac
case "$5" in inser-releases/*) key="$FAKE_R2/\${5#inser-releases/}";; *) exit 97;; esac
if [ "$4" = get ]; then
  [ "$8" = --remote ] || exit 96
  if [ "\${DENIED:-}" = "\${5#inser-releases/}" ]; then echo 'Access denied' >&2; exit 1; fi
  [ -f "$key" ] || { echo 'The specified key does not exist.' >&2; exit 1; }
  cp "$key" "$7"
  exit
fi
[ "$4" = put ] && [ "$8" = --content-type ] && [ "\${10}" = --cache-control ] && [ "\${12}" = --remote ] || exit 95
mkdir -p "$(dirname "$key")"
cp "$7" "$key"
`, { mode: 0o755 })
  const env = { FAKE_R2: dir, FAKE_CALLS: log, PATH: dir + ':/usr/bin:/bin' }
  expect(Bun.which('bunx', { PATH: env.PATH })).toBe(join(dir, 'bunx'))
  const show = (name: string) => existsSync(join(dir, name)) ? readFileSync(join(dir, name), 'utf8') : undefined
  const puts = () => show('calls')!.split('\n').filter(line => line.startsWith('wrangler r2 object put'))
  return { dir, env, show, puts }
}

function release(args: string[], env: Record<string, string> = {}) {
  const result = Bun.spawnSync([process.execPath, '--preload', preload, join(import.meta.dir, 'scripts-release.ts'), ...args], {
    cwd: import.meta.dir,
    stdout: 'pipe',
    stderr: 'pipe',
    env: { ...identity, TMPDIR: scratch, INSER_RELEASE_KEY: keyFile, INSER_RELEASE_PUBLIC_KEY: publicFile, INSER_RELEASE_DIR: releaseDir, ...env },
  })
  return { code: result.exitCode, said: result.stderr.toString() }
}

describe('promote sur R2 simulé', () => {
  const git = (args: string[], cwd: string) => {
    const result = Bun.spawnSync(['git', ...args], { cwd, stdout: 'pipe', stderr: 'pipe', env: identity })
    if (result.exitCode !== 0) throw new Error(`git ${args.join(' ')} : ${result.stderr.toString()}`)
    return result.stdout.toString()
  }

  /** Un dépôt nu qui porte `files`, et de quoi lire un fichier de sa pointe. */
  function repository(files: Record<string, string>) {
    const branch = 'main'
    const dir = mkdtempSync(join(scratch, 'repo-'))
    const bare = join(dir, 'bare.git')
    git(['init', '--quiet', '--bare', '--initial-branch', branch, bare], dir)
    const seed = join(dir, 'seed')
    git(['clone', '--quiet', bare, seed], dir)
    writeFileSync(join(seed, 'README.md'), '# inser-native\n')
    for (const [name, text] of Object.entries(files)) writeFileSync(join(seed, name), text)
    git(['add', '.'], seed)
    git(['commit', '--quiet', '-m', 'seed'], seed)
    git(['push', '--quiet', 'origin', `HEAD:${branch}`], seed)
    const show = (name: string) => {
      const result = Bun.spawnSync(['git', 'show', `${branch}:${name}`], { cwd: bare, stdout: 'pipe', stderr: 'pipe' })
      return result.exitCode === 0 ? result.stdout.toString() : undefined
    }
    return { bare, show, commits: () => git(['rev-list', '--count', branch], bare).trim() }
  }

  const published = [entry('0.1.1', MAC, { notes: ['inser natif : x'], publishedAt: '2026-12-06T10:00:00Z' }), entry('0.1.0')]

  test('wrangler partage un dossier temporaire hors dépôt, supprimé même après échec', () => {
    const repo = bucket({ [CHANNELS.latest]: signCatalog(published, own.privateKey) })
    const args = ['promote', 'v0.1.1']
    const done = release(args, repo.env)
    expect(done.code, done.said).toBe(0)
    const dirs = repo.show('cwd')!.trim().split('\n')
    expect(dirs).toHaveLength(repo.show('calls')!.split('\n').filter(line => line.startsWith('wrangler ')).length)
    expect(repo.puts()).toHaveLength(1)
    expect(new Set(dirs).size).toBe(1)
    expect(dirs[0]!).toStartWith(realpathSync(scratch) + '/')
    expect(existsSync(dirs[0]!)).toBe(false)
    expect(release(args, { ...repo.env, LOGGED_OUT: '1' }).code).toBe(1)
    const failed = repo.show('cwd')!.trim().split('\n').at(-1)!
    expect(failed).not.toBe(dirs[0]!)
    expect(existsSync(failed)).toBe(false)
  })

  test('Stable demande no-cache et signale immédiatement un 404 public', () => {
    const repo = bucket({ [CHANNELS.latest]: signCatalog(published, own.privateKey) })
    const result = release(['promote', 'v0.1.1'], { ...repo.env, DELAYED_KEY: CHANNELS.stable, FAKE_DELAYS: '42' })
    expect(result.code).toBe(1)
    expect(result.said).toContain(CHANNELS.stable + ' absent de l\'adresse publique, relancer')
    expect(repo.show('calls')).not.toContain('pause ')
  })

  test('wrangler déconnecté même avec un code zéro : arrêt avant tout envoi', () => {
    const repo = bucket({ [CHANNELS.latest]: signCatalog(published, own.privateKey) })
    const refused = release(['promote', 'v0.1.1'], { ...repo.env, LOGGED_OUT: '1' })
    expect(refused.code).toBe(1)
    expect(refused.said).toContain('wrangler whoami')
    expect(repo.puts()).toEqual([])
  })

  test('Stable doit être relu et vérifié après envoi', () => {
    const repo = bucket({ [CHANNELS.latest]: signCatalog(published, own.privateKey) })
    const refused = release(['promote', 'v0.1.1'], { ...repo.env, CORRUPT: CHANNELS.stable })
    expect(refused.code).toBe(1)
    expect(refused.said).toContain('signature invalide')
    expect(repo.puts()).toHaveLength(1)
  })

  test('promotion interrompue après R2 : --legacy complète uniquement l’ancien', () => {
    const native = bucket({ [CHANNELS.latest]: signCatalog(published, own.privateKey) })
    const old = published.map(item => forDestination(item, destinations(true)[1]!))
    const legacy = repository({ [CHANNELS.latest]: signCatalog(old, own.privateKey) })
    const env = { ...native.env, INSER_LEGACY_RELEASES_GIT: legacy.bare }
    const args = ['promote', 'v0.1.1']
    expect(release(args, env).code).toBe(0)
    expect(legacy.commits()).toBe('1')
    for (let attempt = 0; attempt < 2; attempt++) {
      const result = release([...args, '--legacy'], env)
      expect(result.code, result.said).toBe(0)
      expect(native.puts()).toHaveLength(1)
      expect(legacy.commits()).toBe('2')
      expect(readCatalog(legacy.show(CHANNELS.stable)!, own.publicKey, 'stable')).toEqual([old[0]!])
    }
  })

  test('copie les entrées d’une version telles quelles, une fois, et seulement pour de vrai', () => {
    const repo = bucket({
      [CHANNELS.latest]: signCatalog(published, own.privateKey),
      [CHANNELS.stable]: signCatalog([entry('0.1.0')], own.privateKey),
    })
    const cache = join(releaseDir, 'dist', 'v0.1.1')
    mkdirSync(cache, { recursive: true })
    writeFileSync(join(cache, CHANNELS.latest), repo.show(CHANNELS.latest)!)
    const dry = release(['promote', 'v0.1.1', '--dry-run'], repo.env)
    expect(dry.code).toBe(0)
    expect(dry.said).toContain('clé publique')
    expect(repo.show('calls')).toBe('')

    const done = release(['promote', 'v0.1.1'], repo.env)
    expect(done.said).toContain('promue')
    expect(done.code).toBe(0)
    expect(readCatalog(repo.show(CHANNELS.stable)!, own.publicKey, 'stable')).toEqual(published)
    expect(readCatalog(repo.show(CHANNELS.latest)!, own.publicKey, 'latest')).toEqual(published)

    const again = release(['promote', 'v0.1.1'], repo.env)
    expect(again.code).toBe(0)
    expect(again.said).toContain('déjà')
    expect(repo.puts()).toHaveLength(1)
  })

  test('une version absente de Dernière, ou plus ancienne que Stable, est refusée', () => {
    const other = entry('0.1.1', MAC, { build: '0.1.1+1234567' })
    const repo = bucket({
      [CHANNELS.latest]: signCatalog(published, own.privateKey),
      [CHANNELS.stable]: signCatalog([other], own.privateKey),
    })
    const env = repo.env
    expect(release(['promote', 'v0.1.2'], env).said).toContain('absente')
    expect(release(['promote', 'v0.1.0'], env).said).toContain('pas plus récente')
    expect(release(['promote', 'v0.1.1'], env).said).toContain('une autre 0.1.1')
    expect(repo.show(CHANNELS.stable)).toBe(signCatalog([other], own.privateKey))
  })

  test('un catalogue signé par une autre clé n’est jamais réécrit', () => {
    const repo = bucket({ [CHANNELS.latest]: signCatalog(published, keyPair().privateKey) })
    const refused = release(['promote', 'v0.1.1'], repo.env)
    expect(refused.code).toBe(1)
    expect(refused.said).toContain('signature invalide')
    expect(repo.show(CHANNELS.stable)).toBeUndefined()
  })

  test('sans clé, rien n’est lu', () => {
    const repo = bucket({})
    const missing = release(['promote', 'v0.1.1'], { ...repo.env, INSER_RELEASE_KEY: join(scratch, 'absente.pem') })
    expect(missing.code).toBe(1)
    expect(missing.said).toContain('clé de release introuvable')
  })

  test('une clé publique déclarée qui n’est pas celle de la clé privée est refusée', () => {
    const wrong = join(scratch, 'wrong.pem')
    writeFileSync(wrong, keyPair().publicPem)
    const refused = release(['promote', 'v0.1.1'], { INSER_RELEASE_PUBLIC_KEY: wrong })
    expect(refused.code).toBe(1)
    expect(refused.said).toContain("n'est pas la clé publique")
  })
})

describe('verify --local', () => {
  function folder(archive: Buffer, declared: Partial<Entry> = {}, key = own.privateKey) {
    const dir = mkdtempSync(join(scratch, 'verify-'))
    mkdirSync(dir, { recursive: true })
    writeFileSync(join(dir, archiveName(MAC)), archive)
    const real = { size: archive.length, sha256: createHash('sha256').update(archive).digest('hex') }
    writeFileSync(join(dir, CHANNELS.latest), signCatalog([entry('0.1.0', MAC, { ...real, ...declared })], key))
    return dir
  }

  test('verify --legacy compare les catalogues aux mêmes octets et refuse une passerelle manquante', () => {
    const dir = folder(Buffer.from('archive'))
    const args = ['verify', '--legacy', '--local', dir]
    expect(release(args).code).toBe(1)
    const legacy = join(dir, 'legacy')
    mkdirSync(legacy)
    const [item] = readCatalog(readFileSync(join(dir, CHANNELS.latest), 'utf8'), own.publicKey, 'latest')
    const old = forDestination(item!, destinations(true)[1]!)
    writeFileSync(join(legacy, CHANNELS.latest), signCatalog([old], own.privateKey))
    expect(release(args).code).toBe(0)
    writeFileSync(join(legacy, CHANNELS.latest), signCatalog([{ ...old, build: '0.1.0+1234567' }], own.privateKey))
    expect(release(args).code).toBe(1)
    expect(release(['verify', '--local', dir]).code).toBe(0)
    expect(release(['verify', '--dry-run', '--legacy']).said).toContain('exige --local')
  })

  test('verify relit la page puis les octets du dmg et détecte toute différence', async () => {
    const item = entry('0.2.0')
    const bytes = Buffer.from('image disque')
    const digest = { size: bytes.length, sha256: createHash('sha256').update(bytes).digest('hex') }
    const page = (body: string, present = false) => Buffer.from(JSON.stringify({ body, assets: present ? [{ name: dmgName(MAC) }] : [] }))
    const check = (metadata: Buffer, image = bytes) => verifyDmg(item, undefined, async url => url.startsWith('https://api.github.com/') ? metadata : image)
    const body = releaseBody(item, 'guide', digest)
    await check(page(body))
    await expect(check(page('ancienne'))).rejects.toThrow('empreinte')
    await expect(check(page(body, true))).rejects.toThrow('joint')
    await expect(check(page('guide'))).rejects.toThrow('empreinte')
    await expect(check(page(body), Buffer.alloc(bytes.length))).rejects.toThrow('SHA-256')
    await expect(check(page(body), bytes.subarray(1))).rejects.toThrow('taille')
  })

  test('accepte un catalogue signé dont l’archive a la taille et le SHA-256 annoncés', () => {
    const checked = release(['verify', '--local', folder(Buffer.from('archive'))])
    expect(checked.said).toContain('archive conforme')
    expect(checked.said).toContain(`${CHANNELS.stable} : absent`)
    expect(checked.code).toBe(0)
  })

  test('refuse une archive altérée, une taille fausse ou une autre clé', () => {
    const sha = release(['verify', '--local', folder(Buffer.from('archive'), { sha256: 'b'.repeat(64) })])
    expect(sha.code).toBe(1)
    expect(sha.said).toContain('sha256 différent')
    const size = release(['verify', '--local', folder(Buffer.from('archive'), { size: 3 })])
    expect(size.code).toBe(1)
    expect(size.said).toContain('annoncés')
    const signed = release(['verify', '--local', folder(Buffer.from('archive'), {}, keyPair().privateKey)])
    expect(signed.code).toBe(1)
    expect(signed.said).toContain('signature invalide')
  })
})

function git(args: string[], cwd: string): string {
  const result = Bun.spawnSync(['git', ...args], { cwd, stdout: 'pipe', stderr: 'pipe' })
  if (result.exitCode !== 0) throw new Error(`git ${args.join(' ')} : ${result.stderr.toString()}`)
  return result.stdout.toString()
}

describe('avis de tiers embarqués', () => {
  const root = import.meta.dir
  const notices = readFileSync(join(root, 'THIRD_PARTY_NOTICES.md'), 'utf8')

  test('make package installe aussi les documents du menu Aide et les licences', () => {
    const config = Bun.TOML.parse(readFileSync(join(root, 'packaging', 'Packager.toml'), 'utf8'))
    const resources = config.resources as Array<{ src: string; target: string }>
    for (const [source, target] of Object.entries(NOTICES)) {
      expect(resources).toContainEqual({ src: `../${source}`, target })
    }
    expect(resources).toContainEqual({ src: '../assets/fonts/Geist-OFL.txt', target: 'assets/fonts/Geist-OFL.txt' })
    for (const { src } of resources) expect(readFileSync(join(root, 'packaging', src), 'utf8').trim()).not.toBe('')
  })

  test('chaque texte de licence cité est embarqué, ou écarté avec sa raison', () => {
    const cited = citedLicenses(notices)
    expect(cited).toContain('assets/file-icons/LICENSE')
    for (const path of cited) {
      expect(existsSync(join(root, path))).toBe(true)
      expect(path in NOTICES || path in NOT_BUNDLED).toBe(true)
    }
    for (const path of Object.keys(NOTICES)) expect(existsSync(join(root, path))).toBe(true)
    for (const path of Object.keys(NOT_BUNDLED)) expect(cited).toContain(path)
    // Le texte cité se lit depuis l'avis embarqué, au même chemin relatif.
    expect(NOTICES['THIRD_PARTY_NOTICES.md']).toBe('THIRD_PARTY_NOTICES.md')
    expect(NOTICES['assets/file-icons/LICENSE']).toBe('assets/file-icons/LICENSE')
    for (const path of ['assets/licenses/LICENSE-APACHE', 'assets/licenses/LICENSE-LUCIDE', 'assets/fonts/Geist-OFL.txt']) {
      expect(cited).toContain(path)
      expect(NOTICES[path]).toBe(path)
    }
    const icons = readFileSync(join(root, 'assets/licenses/LICENSE-LUCIDE'), 'utf8')
    expect(icons).toContain('ISC License')
    expect(icons).toContain('The MIT License (MIT)')
    expect(icons).toContain('Cole Bemis')
  })

  test('les avis attendus sont ceux du commit, jamais vides', () => {
    const expected = expectedNotices(path => readFileSync(join(root, path), 'utf8'))
    expect([...expected.keys()]).toEqual(Object.values(NOTICES))
    expect(expected.get('THIRD_PARTY_NOTICES.md')).toBe(notices)
    expect(() => expectedNotices(() => '  \n')).toThrow('vide')
  })

  test('une app extraite sans avis, avec un avis changé ou illisible est refusée', () => {
    const expected = new Map([
      ['THIRD_PARTY_NOTICES.md', '# Avis\n'],
      ['assets/file-icons/LICENSE', 'MIT\n'],
    ])
    const app = join(mkdtempSync(join(scratch, 'notices-')), 'inser.app')
    const write = (target: string, text: string) => {
      const path = join(app, 'Contents', 'Resources', target)
      mkdirSync(dirname(path), { recursive: true })
      writeFileSync(path, text)
      return path
    }
    write('THIRD_PARTY_NOTICES.md', '# Avis\n')
    expect(() => checkNotices(app, expected)).toThrow('assets/file-icons/LICENSE manquant')
    mkdirSync(join(app, 'Contents', 'Resources', 'assets', 'file-icons', 'LICENSE'), { recursive: true })
    expect(() => checkNotices(app, expected)).toThrow('manquant')
    rmSync(join(app, 'Contents', 'Resources', 'assets', 'file-icons', 'LICENSE'), { recursive: true })
    const license = write('assets/file-icons/LICENSE', 'MIT modifiée\n')
    expect(() => checkNotices(app, expected)).toThrow('différent')
    write('assets/file-icons/LICENSE', 'MIT\n')
    expect(() => checkNotices(app, expected)).not.toThrow()
    if (process.getuid?.() !== 0) {
      chmodSync(license, 0o000)
      expect(() => checkNotices(app, expected)).toThrow('illisible')
      chmodSync(license, 0o644)
    }
  })
})

function digestOf(path: string): string {
  return createHash('sha256').update(readFileSync(path)).digest('hex')
}

/** Les entrées d'un .icns complet en Retina : 128 à 512 @1x, 16 à 512 @2x (ic10 : 1024 px). */
const RETINA = ['ic07', 'ic08', 'ic09', 'ic10', 'ic11', 'ic12', 'ic13', 'ic14']

/** Un .icns factice (en-tête et entrées bien formés, en-têtes PNG avec dimensions) : de quoi vérifier sa structure et ses octets. */
function fakeIcns(types: string[] = RETINA, tag = 'factice'): Buffer {
  const chunks = types.map(type => {
    const side = [128, 256, 512, 1024, 32, 64, 256, 512][RETINA.indexOf(type)] ?? 64
    const png = Buffer.alloc(33)
    Buffer.from('89504e470d0a1a0a0000000d49484452', 'hex').copy(png)
    png.writeUInt32BE(side, 16)
    png.writeUInt32BE(side, 20)
    const payload = Buffer.concat([png, Buffer.from(`${type}:${tag}`)])
    const header = Buffer.alloc(8)
    header.write(type, 0, 'latin1')
    header.writeUInt32BE(8 + payload.length, 4)
    return Buffer.concat([header, payload])
  })
  const body = Buffer.concat(chunks)
  const header = Buffer.alloc(8)
  header.write('icns', 0, 'latin1')
  header.writeUInt32BE(8 + body.length, 4)
  return Buffer.concat([header, body])
}

/** L'Info.plist XML que cargo-packager écrit pour inser.app (CFBundleVersion : son horodatage). */
function infoPlist(fields: Record<string, string>): string {
  const entries = Object.entries({
    CFBundleExecutable: 'inser',
    CFBundleName: 'Inser',
    CFBundleDisplayName: 'Inser',
    CFBundleIdentifier: 'dev.inser.test',
    CFBundlePackageType: 'APPL',
    CFBundleShortVersionString: '0.1.2',
    CFBundleVersion: '0.1.2',
    CFBundleIconFile: 'inser.icns',
    ...fields,
  })
    .filter(([, value]) => value !== '')
    .map(([key, value]) => `<key>${key}</key><string>${value}</string>`)
    .join('')
  return `<?xml version="1.0" encoding="UTF-8"?>\n<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">\n<plist version="1.0"><dict>${entries}</dict></plist>\n`
}

/** Une app factice (copie de /usr/bin/true) avec ses avis, et de quoi la signer ad hoc et l'archiver comme `build`. */
function fakeApp() {
  const dir = mkdtempSync(join(scratch, 'archive-'))
  const app = join(dir, 'inser.app')
  mkdirSync(join(app, 'Contents', 'MacOS'), { recursive: true })
  copyFileSync('/usr/bin/true', join(app, 'Contents', 'MacOS', 'inser'))
  chmodSync(join(app, 'Contents', 'MacOS', 'inser'), 0o755)
  writeFileSync(join(app, 'Contents', 'Info.plist'), infoPlist({}))
  mkdirSync(join(app, 'Contents', 'Resources'), { recursive: true })
  writeFileSync(join(app, 'Contents', 'Resources', 'inser.icns'), fakeIcns())
  const icon = icnsDigest(fakeIcns(), 'icône factice')
  const notices = new Map([
    ['THIRD_PARTY_NOTICES.md', '# Avis\n'],
    ['assets/file-icons/LICENSE', 'MIT\n'],
  ])
  for (const [target, text] of notices) {
    mkdirSync(dirname(join(app, 'Contents', 'Resources', target)), { recursive: true })
    writeFileSync(join(app, 'Contents', 'Resources', target), text)
  }
  const pack = (name: string) => {
    const signed = Bun.spawnSync(['/usr/bin/codesign', '--force', '--deep', '--sign', '-', app], { stdout: 'pipe', stderr: 'pipe' })
    if (signed.exitCode !== 0) throw new Error(signed.stderr.toString())
    const archive = join(dir, name)
    const packed = Bun.spawnSync(['tar', '--no-xattrs', '--no-mac-metadata', '-czf', archive, 'inser.app'], { cwd: dir, env: { ...process.env, COPYFILE_DISABLE: '1' } })
    if (packed.exitCode !== 0) throw new Error('tar')
    return archive
  }
  return { dir, app, pack, notices, icon }
}

/**
 * De faux `codesign`, `xcrun`, `spctl` et `syspolicy_check` en tête de PATH, qui notent leurs appels :
 * rien ne part chez Apple. `codesign` délègue au vrai sauf `-dvvv` avec FAKE_DETAILS, et remplace
 * FAKE_MUTATE pendant `--verify` ; `xcrun notarytool submit` échoue sauf avec FAKE_SUBMIT (l'identifiant
 * rendu ; `kill` : tue le processus appelant par SIGKILL), crée le dossier FAKE_BLOCK s'il est donné
 * (le reçu ne peut plus être écrit), `info` répond FAKE_STATUS (`Invalid` par défaut) et `log` ne rend son journal qu'avec
 * FAKE_LOG=ok. Une sonde vérifie que ce sont bien eux qui répondent avant `run`.
 *
 * US50 · les scripts sont écrits une fois pour tout le fichier ({@link fakeToolsBin}) : le premier `exec`
 * d'un exécutable neuf coûte à macOS environ 100 ms (examen du fichier), plusieurs secondes sous
 * charge, contre 3 ms pour un script déjà lancé. Chaque appel garde son propre journal d'appels et ses
 * sondes ; seul le dossier des scripts, identique d'un appel à l'autre, est partagé.
 */
function withFakeTools<T>(env: Record<string, string>, run: (calls: () => string[]) => T): T {
  const bin = fakeToolsBin()
  const callsFile = join(mkdtempSync(join(scratch, 'appels-')), 'appels.log')
  writeFileSync(callsFile, '')
  const saved = new Map<string, string | undefined>()
  const set = (name: string, value: string) => {
    if (!saved.has(name)) saved.set(name, process.env[name])
    process.env[name] = value
  }
  set('PATH', `${bin}:/usr/bin:/bin`)
  set('FAKE_CALLS', callsFile)
  for (const [name, value] of Object.entries(env)) set(name, value)
  const calls = () => readFileSync(callsFile, 'utf8').split('\n').filter(Boolean)
  try {
    // Résolus comme le script les résout (`spawn` : Bun.which sur le PATH courant, env explicite).
    for (const tool of Object.keys(FAKE_TOOLS)) {
      const found = Bun.which(tool, { PATH: process.env.PATH ?? '' })
      if (found !== join(bin, tool)) throw new Error(`faux ${tool} introuvable (${found}) : test arrêté avant tout appel réel`)
      Bun.spawnSync([found, 'sonde'], { stdout: 'ignore', stderr: 'ignore', env: { ...process.env } })
      if (!calls().includes(`${tool} sonde`)) throw new Error(`faux ${tool} non employé : test arrêté avant tout appel réel`)
    }
    writeFileSync(callsFile, '')
    return run(calls)
  } finally {
    for (const [name, value] of saved) {
      if (value === undefined) delete process.env[name]
      else process.env[name] = value
    }
  }
}

/** Le corps des faux outils de {@link withFakeTools} (`#!/bin/sh` ajouté à l'écriture). */
const FAKE_TOOLS: Record<string, string> = {
  hdiutil: [
    'printf "hdiutil %s\\n" "$*" >> "$FAKE_CALLS"',
    'case "$1" in',
    '  sonde) exit 0 ;;',
    '  create) for last; do :; done; tar -cf "$last" -C "$3" . ;;',
    '  attach) for last; do :; done; while [ "$1" != -mountpoint ]; do shift; done; tar -xf "$last" -C "$2" ;;',
    '  detach) mv "$2" "$(mktemp -d "$FAKE_DMG/volume.XXXXXX")/contenu" && mkdir "$2" ;;',
    '  *) exit 98 ;;',
    'esac',
  ].join('\n'),
  codesign: [
    'printf "codesign %s\\n" "$*" >> "$FAKE_CALLS"',
    'if [ -n "$FAKE_MUTATE" ] && [ "$1" = "--verify" ]; then printf remplacée > "$FAKE_MUTATE"; fi',
    'if [ "$1" = "-dvvv" ] && [ -n "$FAKE_DETAILS" ]; then',
    '  case "$2" in */inser-voice) sed "s/^Identifier=dev.inser.app$/Identifier=${FAKE_VOICE:-dev.inser.app.voice}/" "$FAKE_DETAILS" >&2 ;; */inser-speech) sed "s/^Identifier=dev.inser.app$/Identifier=dev.inser.app.speech/" "$FAKE_DETAILS" >&2 ;; *) cat "$FAKE_DETAILS" >&2 ;; esac',
    '  exit 0',
    'fi',
    'if [ -n "$FAKE_DMG" ]; then exit 0; fi',
    'exec /usr/bin/codesign "$@"',
  ].join('\n'),
  xcrun: [
    'printf "xcrun %s\\n" "$*" >> "$FAKE_CALLS"',
    'if [ "$1" = notarytool ]; then',
    '  case "$2" in',
    '    submit) if [ "$FAKE_SUBMIT" = kill ]; then kill -9 "$PPID"; exit 0; fi',
    '      if [ -n "$FAKE_BLOCK" ]; then mkdir -p "$FAKE_BLOCK"; fi',
    '      if [ -n "$FAKE_SUBMIT" ]; then printf \'{"id":"%s"}\\n\' "$FAKE_SUBMIT"; exit 0; fi',
    '      echo "envoi refusé" >&2; exit 98 ;;',
    '    wait) exit 0 ;;',
    '    info) printf \'{"id":"%s","status":"%s"}\\n\' "$3" "${FAKE_STATUS:-Invalid}"; exit 0 ;;',
    '    log) for last; do :; done',
    '      if [ "$FAKE_LOG" = ok ]; then printf \'{"issues":[]}\\n\' > "$last"; exit 0; fi',
    '      echo "réseau indisponible" >&2; exit 69 ;;',
    '  esac',
    '  exit 99',
    'fi',
    'exit 0',
  ].join('\n'),
  spctl: ['printf "spctl %s\\n" "$*" >> "$FAKE_CALLS"', 'for last; do :; done', 'printf "%s: accepted\\nsource=Notarized Developer ID\\norigin=%s\\n" "$last" "$FAKE_ORIGIN" >&2'].join('\n'),
  syspolicy_check: 'printf "syspolicy_check %s\\n" "$*" >> "$FAKE_CALLS"',
}

let fakeBin: string | undefined

/** Le dossier des faux outils, écrit au premier appel puis gardé jusqu'à la fin du fichier. */
function fakeToolsBin(): string {
  if (fakeBin === undefined) {
    const bin = mkdtempSync(join(scratch, 'bin-'))
    for (const [name, body] of Object.entries(FAKE_TOOLS)) writeFileSync(join(bin, name), `#!/bin/sh\n${body}\n`, { mode: 0o755 })
    fakeBin = bin
  }
  return fakeBin
}

/**
 * US50 · l'échéance d'un test qui passe par {@link withFakeTools} : il lance des scripts et des outils
 * réels en série (sondes, `codesign`, `tar`, faux `xcrun`), soit 1 à 3 s sur un poste calme, mais
 * plus de 5 s (l'échéance par défaut de Bun) sous compilation parallèle. À l'échéance, Bun tue le
 * lancement en cours (« killed 1 dangling process ») et la sonde signale alors « faux … non
 * employé » : conséquence du délai, pas un autre défaut. La même que {@link PROCESS_TIMEOUT_MS}.
 */
const FAKE_TOOLS_TIMEOUT_MS = PROCESS_TIMEOUT_MS

describe('signature de distribution', () => {
  const TEAM = 'ABCDE12345'
  const IDENTITY = `Developer ID Application: Exemple SAS (${TEAM})`

  test('la configuration vient de l’environnement, complète, jamais devinée', () => {
    expect(signingFrom({ INSER_SIGN_IDENTITY: IDENTITY, INSER_NOTARY_PROFILE: 'inser-notary' })).toEqual({
      signing: { identity: IDENTITY, team: TEAM, profile: 'inser-notary' },
      team: TEAM,
      problems: [],
    })
    const none = signingFrom({})
    expect(none.signing).toBeUndefined()
    expect(none.problems.join(' ')).toContain('INSER_SIGN_IDENTITY absente')
    expect(none.problems.join(' ')).toContain('INSER_NOTARY_PROFILE absent')
    for (const identity of ['-', 'Apple Development: Exemple (ABCDE12345)', 'Developer ID Installer: Exemple (ABCDE12345)', 'Developer ID Application: Exemple']) {
      const refused = signingFrom({ INSER_SIGN_IDENTITY: identity, INSER_NOTARY_PROFILE: 'p' })
      expect(refused.signing).toBeUndefined()
      expect(refused.problems[0]).toContain('attendu')
    }
    expect(signingFrom({ INSER_SIGN_IDENTITY: IDENTITY, INSER_NOTARY_PROFILE: 'a b' }).problems[0]).toContain('profil')
    expect(signingFrom({ INSER_SIGN_IDENTITY: IDENTITY }).signing).toBeUndefined()
    // L'équipe se lit sans profil de notarisation (contrôle à blanc), jamais d'une identité invalide.
    expect(signingFrom({ INSER_SIGN_IDENTITY: IDENTITY })).toEqual({ team: TEAM, problems: [expect.stringContaining('INSER_NOTARY_PROFILE absent')] })
    expect(signingFrom({ INSER_SIGN_IDENTITY: IDENTITY, INSER_NOTARY_PROFILE: 'a b' }).team).toBe(TEAM)
    expect(signingFrom({ INSER_SIGN_IDENTITY: 'Apple Development: Exemple (ABCDE12345)' }).team).toBeUndefined()
    expect(signingFrom({}).team).toBeUndefined()
  })

  const developerId = [
    'Executable=/tmp/inser.app/Contents/MacOS/inser',
    'Identifier=dev.inser.app',
    'Format=app bundle with Mach-O thin (arm64)',
    'CodeDirectory v=20500 size=1234 flags=0x10000(runtime) hashes=30+7 location=embedded',
    'CDHash=0123456789abcdef0123456789abcdef01234567',
    'Authority=Developer ID Application: Exemple SAS (ABCDE12345)',
    'Authority=Developer ID Certification Authority',
    'Authority=Apple Root CA',
    'Timestamp=15 Dec 2026 at 10:00:00',
    `TeamIdentifier=${TEAM}`,
    'Runtime Version=15.0.0',
  ].join('\n')
  test.skipIf(process.platform !== 'darwin')('publish --legacy interrompu entre R2 et GitHub reprend sans renvoyer ni recompiler', () => {
    const { dir, app } = fakeApp()
    const source = join(dir, 'source')
    const native = join(dir, 'native.git')
    const legacy = join(dir, 'legacy.git')
    const dist = join(dir, 'outputs')
    const output = join(dist, 'dist', 'v0.1.2')
    const tools = join(dir, 'tools')
    mkdirSync(tools)
    git(['init', '-q', '-b', 'main', source], dir)
    const put = (path: string, value: string | Buffer) => {
      mkdirSync(dirname(join(source, path)), { recursive: true })
      writeFileSync(join(source, path), value)
    }
    for (const name of [...Object.keys(NOTICES), 'packaging/install.sh', 'scripts-release.ts']) put(name, readFileSync(join(import.meta.dir, name)))
    put(BUNDLE_ICON, fakeIcns())
    put('Cargo.toml', '[workspace.package]\nversion = "0.1.2"\n')
    put('Cargo.lock', '[[package]]\nname = "inser-app"\nversion = "0.1.2"\n')
    put('packaging/Packager.toml', 'product-name = "Inser"\nversion = "0.1.2"\n')
    put('crates/inser-core/src/harness/package.rs', 'pub const KERNEL_BUILD: &str = "0.1.2+abcdef0";\n')
    git(['add', '.'], source)
    git(['commit', '-qm', 'version de test'], source)
    git(['clone', '-q', '--bare', source, native], dir)
    git(['remote', 'add', 'origin', native], source)
    git(['init', '-q', '-b', 'main', 'old'], dir)
    git(['commit', '--allow-empty', '-qm', 'ancien'], join(dir, 'old'))
    git(['clone', '-q', '--bare', 'old', legacy], dir)
    const details = join(dir, 'details')
    writeFileSync(details, developerId)
    writeFileSync(join(app, 'Contents', 'CodeResources'), 'ticket')
    const shell = (name: string, code: string) => writeFileSync(join(tools, name), '#!/bin/sh\nset -eu\n' + code, { mode: 0o755 })
    shell('rustc', 'echo "host: aarch64-apple-darwin"')
    shell('cargo', [
      'echo "cargo $*" >> "$FAKE_CALLS"',
      'if [ "$1" = build ]; then echo "$INSER_BUILD" > "$FAKE_DMG/build"; exit 0; fi',
      'out="$INSER_RELEASE_DIR/packager/v0.1.2/Inser.app"',
      'ditto "$FAKE_DMG/inser.app" "$out"',
      'cat "$FAKE_DMG/build" >> "$out/Contents/MacOS/inser"',
      'echo voix > "$out/Contents/MacOS/inser-voice"',
      'echo lecture > "$out/Contents/MacOS/inser-speech"',
    ].join('\n'))
    // GitHub sans réseau : une page et un dossier de fichiers par dépôt.
    writeFileSync(join(tools, 'gh'), `#!${process.execPath}
import * as fs from 'node:fs'
import { basename } from 'node:path'
const args = process.argv.slice(2)
const option = key => args[args.indexOf(key)+1]
const repo = option('--repo')
const dir = process.env.FAKE_DMG + '/' + repo
const file = dir + '/page'
fs.appendFileSync(process.env.FAKE_CALLS, 'gh ' + args.join(' ') + '\\n')
switch (args[1]) {
  case 'view':
    if (!fs.existsSync(file)) { console.error('not found'); process.exit(1) }
    console.log(JSON.stringify({ isDraft: !fs.existsSync(dir+'/public'), body: fs.readFileSync(file,'utf8'), assets: fs.readdirSync(dir).filter(name=>name.startsWith('inser-')).map(name=>({name})) }))
    break
  case 'create':
    if (repo.endsWith('inser-releases') && process.env.STOP) throw Error('coupure simulée')
    fs.mkdirSync(dir, {recursive:true})
    fs.copyFileSync(option('--notes-file'),file)
    if (!args.includes('--draft')) fs.writeFileSync(dir+'/public','')
    break
  case 'upload': fs.copyFileSync(args[3],dir+'/'+basename(args[3])); break
  case 'download': fs.copyFileSync(dir+'/'+option('--pattern'),option('--dir')+'/'+option('--pattern')); break
  case 'edit': fs.writeFileSync(dir+'/public',''); break
  default: process.exit(99)
}`, { mode: 0o755 })
    const r2 = bucket()
    const dmgKey = 'v0.1.2/' + dmgName(MAC)
    const archiveKey = 'v0.1.2/' + archiveName(MAC)
    withFakeTools({ FAKE_DETAILS: details, FAKE_DMG: dir, FAKE_STATUS: 'Accepted', FAKE_SUBMIT: '2efe2717-52ef-43a5-96dc-0797e4ca1041', FAKE_ORIGIN: IDENTITY }, calls => {
      const publish = (error = '', options: Record<string, string> = {}, args = ['publish', 'v0.1.2', '--legacy']) => {
        const env = {
          ...process.env, PATH: tools + ':' + r2.dir + ':' + process.env.PATH, ...options,
          TMPDIR: scratch, FAKE_R2: r2.dir, INSER_RELEASE_KEY: keyFile, INSER_RELEASE_PUBLIC_KEY: publicFile, INSER_RELEASE_DIR: dist,
          INSER_LEGACY_RELEASES_GIT: legacy, INSER_SIGN_IDENTITY: IDENTITY, INSER_NOTARY_PROFILE: 'essai',
        }
        expect(Bun.which('gh', { PATH: env.PATH })).toBe(join(tools, 'gh'))
        expect(Bun.which('bunx', { PATH: env.PATH })).toBe(join(r2.dir, 'bunx'))
        const result = Bun.spawnSync([process.execPath, '--preload', preload, 'scripts-release.ts', ...args, ...(options.DRY ? ['--dry-run'] : [])], { cwd: source, env, stderr: 'pipe' })
        expect(result.exitCode, result.stderr.toString()).toBe(error ? 1 : 0)
        if (error) expect(result.stderr.toString()).toContain(error)
        return result.stderr.toString()
      }
      publish('wrangler whoami', { LOGGED_OUT: '1' })
      expect(git(['tag'], native)).toBe('')
      publish('lecture de ' + archiveKey + ' impossible', { DENIED: archiveKey })
      expect(calls().filter(line => line.includes('object put'))).toHaveLength(0)
      const start = calls().length
      const timeout = publish('SHA-256 différent à l\'adresse publique, catalogue inchangé', {
        DELAYED_KEY: dmgKey, FAKE_DELAYS: Array(30).fill('171').join(','),
      })
      expect(r2.show(CHANNELS.latest)).toBeUndefined()
      const expired = calls().slice(start)
      expect(expired.filter(line => line === 'GET ' + RELEASES + dmgKey)).toHaveLength(24)
      expect(expired.filter(line => line.startsWith('pause '))).toEqual(Array(23).fill('pause 15000'))
      expect(timeout).toContain('404 en cache chez Cloudflare (âge 171 s)')
      expect(timeout).toContain('relancer la même commande')
      const retry = calls().length
      publish('SHA-256', { CORRUPT: dmgKey, DELAYED_KEY: archiveKey, FAKE_DELAYS: '42' })
      const retried = calls().slice(retry)
      expect(retried.filter(line => line === 'GET ' + RELEASES + archiveKey)).toHaveLength(2)
      expect(retried.filter(line => line === 'GET ' + RELEASES + dmgKey)).toHaveLength(1)
      expect(retried.filter(line => line.startsWith('pause '))).toEqual(['pause 15000'])
      expect(r2.show(CHANNELS.latest)).toBeUndefined()
      const installer = publish('signature invalide', {
        CORRUPT: CHANNELS.latest, DELAYED_KEY: 'install.sh', FAKE_DELAYS: 'network,15',
      }, ['publish', 'v0.1.2', '--rebuild', '--legacy'])
      expect(installer).toContain('connexion interrompue')
      expect(installer).toContain('prochain essai dans 15 s')
      expect(calls().filter(line => line === 'GET ' + RELEASES + 'install.sh')).toHaveLength(3)
      // Une seule compilation, de l'app puis de ses deux programmes de voix, signés avant elle à leur nom.
      expect(calls().filter(line => line.startsWith('cargo build'))).toEqual([
        'cargo build --release --locked -p inser-app',
        'cargo build --release --locked -p inser-voice --features engine,speech --bin inser-voice --bin inser-speech',
      ])
      const signed = calls().filter(line => line.startsWith('codesign --force') && !line.endsWith('.dmg'))
      expect(signed).toHaveLength(3)
      expect(signed[0]).toMatch(/--options runtime --timestamp --identifier dev\.inser\.app\.voice --entitlements \S+inser-voice\.entitlements .*\/Contents\/MacOS\/inser-voice$/)
      expect(signed[1]).toMatch(/--options runtime --timestamp --identifier dev\.inser\.app\.speech --entitlements \S+inser-speech\.entitlements .*\/Contents\/MacOS\/inser-speech$/)
      expect(signed[2]).not.toContain('entitlements')
      expect(calls().some(line => line.startsWith('gh release create') && line.includes('makescape/inser-releases'))).toBe(false)
      publish('coupure simulée', { STOP: '1' })
      const before = calls().length
      publish('', { DRY: '1' })
      publish('', { DRY: '1' }, ['promote', 'v0.1.2', '--legacy'])
      expect(calls().slice(before).filter(line => /^(GET|wrangler|gh|cargo|spctl|xcrun|syspolicy_check) /.test(line))).toEqual([])
      const resume = calls().length
      publish('', { DELAYED_KEY: dmgKey, FAKE_DELAYS: '171' })
      expect(calls().slice(resume).filter(line => line === 'GET ' + RELEASES + dmgKey)).toHaveLength(2)
      publish()
      publish('', {}, ['verify', 'v0.1.2', '--legacy'])
      const checked = calls().length
      publish('', {}, ['verify', 'v0.1.2'])
      expect(calls().slice(checked).some(line => line.includes('makescape/inser-releases') || line.startsWith('wrangler'))).toBe(false)
      publish('sha256 différent', { CORRUPT: archiveKey }, ['verify'])
      publish('signature invalide', { CORRUPT: CHANNELS.latest }, ['verify'])
      publish('SHA-256 différent de la page', { CORRUPT: dmgKey }, ['verify'])
      expect(git(['rev-list', '--count', 'main'], legacy).trim()).toBe('2')
      expect(calls().filter(line => line.startsWith('cargo build'))).toHaveLength(2)
      expect(calls().filter(line => line.startsWith('xcrun notarytool submit'))).toHaveLength(2)
      const uploads = calls().filter(line => line.startsWith('gh release upload'))
      expect(uploads).toHaveLength(1)
      expect(uploads[0]).toContain('--repo makescape/inser-releases')
      const puts = () => calls().filter(line => line.startsWith('wrangler r2 object put'))
      expect(puts()).toHaveLength(5)
      const latestPut = calls().findIndex(line => line.includes('object put inser-releases/' + CHANNELS.latest))
      for (const key of [archiveKey, dmgKey]) expect(calls().slice(0, latestPut)).toContain('GET ' + RELEASES + key)
      for (const [key, type] of [[archiveKey, 'application/gzip'], [dmgKey, 'application/x-apple-diskimage'], ['install.sh', 'text/x-shellscript'], [CHANNELS.latest, 'application/json'], [CHANNELS.stable, 'application/json']] as const) {
        const put = puts().find(line => line.includes('inser-releases/' + key + ' --file '))!
        const cache = key.startsWith('v') ? 'public, max-age=31536000, immutable' : 'no-cache'
        expect(put).toEndWith('--content-type ' + type + ' --cache-control ' + cache + ' --remote')
        expect(calls().slice(calls().indexOf(put)).includes('GET ' + RELEASES + key)).toBe(true)
      }
      expect(r2.show('install.sh')).toBe(git(['show', 'HEAD:packaging/install.sh'], source))
      expect(readCatalog(r2.show(CHANNELS.stable)!, own.publicKey, 'stable')).toEqual([])
      const a = readCatalog(r2.show(CHANNELS.latest)!, own.publicKey, 'latest')
      const b = readCatalog(git(['show', 'main:' + CHANNELS.latest], legacy), own.publicKey, 'latest')
      expect(b).toEqual([forDestination(a[0]!, destinations(true)[1]!)])
      const record = JSON.parse(readFileSync(join(output, 'build.json'), 'utf8'))
      expect(record.dmg.sha256).toBe(digestOf(join(r2.dir, dmgKey)))
      expect(existsSync(join(dir, 'makescape/inser-releases', dmgName(MAC)))).toBe(false)
      writeFileSync(join(r2.dir, 'install.sh'), 'ancien')
      publish()
      expect(puts()).toHaveLength(6)
      expect(r2.show('install.sh')).toBe(git(['show', 'HEAD:packaging/install.sh'], source))
      writeFileSync(join(r2.dir, archiveKey), 'autres octets')
      publish('immuable')
      expect(puts()).toHaveLength(6)
      expect(r2.show(archiveKey)).toBe('autres octets')
    })
  })

  test('dmg : reprise de la même soumission, montage en lecture seule et refus des octets modifiés', () => {
    const { dir, app } = fakeApp()
    const details = join(dir, 'details')
    writeFileSync(details, developerId)
    const signed = { identity: IDENTITY, team: TEAM, profile: 'essai' }
    const id = '2efe2717-52ef-43a5-96dc-0797e4ca1041'
    const env = { FAKE_DETAILS: details, FAKE_DMG: dir, FAKE_SUBMIT: id, FAKE_STATUS: 'In Progress' }
    const output = join(dir, dmgName(MAC))
    const make = () => buildDmg(app, dir, '0.2.0+abcdef0', MAC, signed, 'submission-app', output)
    withFakeTools(env, calls => {
      expect(make).toThrow('toujours en cours')
      expect(calls().filter(line => line.includes('notarytool submit'))).toHaveLength(1)
      expect(calls().find(line => line.includes('notarytool submit'))).toContain('.dmg --keychain-profile essai')
      expect(calls().find(line => line.startsWith('hdiutil create'))).toContain('-volname Inser ')
      expect(calls().some(line => line.startsWith('codesign') && line.includes('--timestamp') && line.endsWith('.dmg'))).toBe(true)
    })
    withFakeTools({ ...env, FAKE_STATUS: 'Accepted' }, calls => {
      const result = make()
      expect(result.receipt.id).toBe(id)
      expect(result.dmg).toEqual({ size: readFileSync(output).length, sha256: digestOf(output), notarization: id })
      expect(calls().some(line => line.includes('notarytool submit') || line.includes('hdiutil create'))).toBe(false)
      expect(calls().some(line => line.startsWith('spctl --assess --type open --context context:primary-signature'))).toBe(true)
      expect(calls().some(line => line.startsWith('hdiutil attach') && line.includes('-readonly'))).toBe(true)
      expect(calls().some(line => line.startsWith('codesign --verify') && line.endsWith('/Inser.app'))).toBe(true)
      expect(calls().some(line => line.startsWith('xcrun stapler validate') && line.endsWith('.dmg'))).toBe(true)
      writeFileSync(join(app, 'Contents', 'CodeResources'), 'autres octets')
      expect(() => checkDmg(output, app, TEAM, true)).toThrow('diffère')
      expect(calls().filter(line => line.startsWith('hdiutil detach'))).toHaveLength(2)
    })
    const other = mkdtempSync(join(scratch, 'unknown-'))
    withFakeTools({ ...env, FAKE_SUBMIT: '' }, calls => {
      const submit = () => buildDmg(app, other, '0.2.0+abcdef0', MAC, signed, 'submission-app', output)
      expect(submit).toThrow('notarize-reconcile')
      expect(submit).toThrow('--dmg')
      expect(calls().filter(line => line.includes('notarytool submit'))).toHaveLength(1)
    })
  })

  const adhoc = [
    'Executable=/tmp/inser.app/Contents/MacOS/inser',
    'CodeDirectory v=20400 size=1234 flags=0x2(adhoc) hashes=30+7 location=embedded',
    'Signature=adhoc',
    'TeamIdentifier=not set',
  ].join('\n')

  test('Developer ID : autorité, chaîne, équipe, horodatage et runtime renforcé exigés', () => {
    expect(() => checkSignature(developerId, 'developer-id', TEAM)).not.toThrow()
    expect(() => checkSignature(adhoc, 'developer-id', TEAM)).toThrow('ad hoc')
    expect(() => checkSignature(developerId, 'developer-id', 'ZZZZZ99999')).toThrow('équipe')
    expect(() => checkSignature(developerId.replace('Timestamp=', 'Signed Time='), 'developer-id', TEAM)).toThrow('horodatage')
    expect(() => checkSignature(developerId.replace('0x10000(runtime)', '0x0(none)'), 'developer-id', TEAM)).toThrow('runtime')
    expect(() => checkSignature(developerId.replace('Developer ID Application: Exemple SAS', 'Apple Development: Exemple SAS'), 'developer-id', TEAM)).toThrow('autorité')
    expect(() => checkSignature(developerId.replace('Authority=Apple Root CA', 'Authority=Autre CA'), 'developer-id', TEAM)).toThrow('chaîne')
    expect(() => checkSignature(adhoc, 'adhoc')).not.toThrow()
    expect(() => checkSignature(developerId, 'adhoc')).toThrow('ad hoc attendue')
  })

  // DEV-INS-1 : macOS (TCC) rattache les autorisations à l'exigence désignée d'une signature
  // Developer ID, faite de l'identifiant signé et de l'équipe. Deux versions de mêmes identifiant
  // et équipe gardent les autorisations ; un autre identifiant les ferait toutes redemander.
  test('Developer ID : identifiant signé de Packager.toml exigé, stable d’une version à l’autre', () => {
    const packager = Bun.TOML.parse(readFileSync(join(import.meta.dir, 'packaging', 'Packager.toml'), 'utf8'))
    expect(packager['product-name']).toBe('Inser')
    expect(packager.binaries).toEqual([{ path: 'inser', main: true }])
    expect(packager.identifier).toBe('dev.inser.app')
    const signedAs = (identifier: string) => developerId.replace(/^Identifier=.*$/m, `Identifier=${identifier}`)
    // Deux versions successives signées par la même équipe, sous l'identifiant de Packager.toml.
    expect(() => checkSignature(signedAs(packager.identifier as string), 'developer-id', TEAM)).not.toThrow()
    expect(() => checkSignature(signedAs('dev.inser.app').replace(/^CDHash=.*$/m, `CDHash=${'b'.repeat(40)}`), 'developer-id', TEAM)).not.toThrow()
    for (const other of ['dev.inser.autre', 'dev.inser.app.beta', 'inser', 'DEV.INSER.APP']) {
      expect(() => checkSignature(signedAs(other), 'developer-id', TEAM)).toThrow(`identifiant signé ${other}, dev.inser.app attendu`)
    }
    expect(() => checkSignature(developerId.replace(/^Identifier=.*\n/m, ''), 'developer-id', TEAM)).toThrow('identifiant signé absent, dev.inser.app attendu')
    // Une build ad hoc (jamais publiée) n'est pas concernée.
    expect(() => checkSignature(`Identifier=inser-55554944\n${adhoc}`, 'adhoc')).not.toThrow()
  })

  test('Gatekeeper : acceptée, notarisée, de la bonne équipe', () => {
    const accepted = `/tmp/inser.app: accepted\nsource=Notarized Developer ID\norigin=${IDENTITY}\n`
    expect(() => checkAssessment(accepted, TEAM)).not.toThrow()
    expect(() => checkAssessment(accepted.replace('Notarized Developer ID', 'Developer ID'), TEAM)).toThrow('Notarized Developer ID attendue')
    expect(() => checkAssessment('/tmp/inser.app: rejected\nsource=no usable signature\n', TEAM)).toThrow('refusée')
    expect(() => checkAssessment(accepted, 'ZZZZZ99999')).toThrow('équipe')
  })

  test('la notarisation n’est acquise qu’Accepted', () => {
    const id = '2efe2717-52ef-43a5-96dc-0797e4ca1041'
    expect(() => notarizationVerdict(JSON.stringify({ id, status: 'Accepted' }), id)).not.toThrow()
    expect(() => notarizationVerdict(JSON.stringify({ id, status: 'In Progress' }), id)).toThrow('reprend')
    expect(() => notarizationVerdict(JSON.stringify({ id, status: 'Invalid' }), id)).toThrow('Invalid, Accepted exigé')
    expect(() => notarizationVerdict(JSON.stringify({ id, status: 'Rejected' }), id)).toThrow('Rejected')
    expect(() => notarizationVerdict('{}', id)).toThrow('état inconnu')
    expect(() => notarizationVerdict('pas du json', id)).toThrow('illisible')
  })

  test('une archive ad hoc du cache ne sert jamais la publication', () => {
    expect(cacheServes('adhoc', 'developer-id')).toBe(false)
    // Un build.json d'avant la signature Developer ID est ad hoc.
    expect(cacheServes(undefined, 'developer-id')).toBe(false)
    expect(cacheServes('developer-id', 'developer-id')).toBe(true)
    expect(cacheServes('adhoc', 'any')).toBe(true)
    expect(cacheServes('developer-id', 'adhoc')).toBe(false)
  })

  // Une app factice signée ad hoc (copie de /usr/bin/true), archivée comme `build` le fait.
  test.skipIf(process.platform !== 'darwin')('extraite, une archive ad hoc passe en ad hoc et est refusée en Developer ID', () => {
    const { app, pack, notices, icon } = fakeApp()
    const archive = pack('ok.tar.gz')
    const expected = { version: '0.1.2', build: '0.1.2+abcdef0', notices, icon }
    expect(checkArchive(archive, { ...expected, signing: 'adhoc' })).toEqual({ embedsBuild: false, size: readFileSync(archive).length, sha256: digestOf(archive) })
    expect(() => checkArchive(archive, { ...expected, signing: 'developer-id', team: TEAM })).toThrow('ad hoc')
    expect(() => checkArchive(archive, { ...expected, signing: 'developer-id' })).toThrow('équipe')
    expect(() => checkArchive(archive, { ...expected, signing: 'adhoc', version: '0.1.3' })).toThrow('CFBundleShortVersionString')
    // Une autre icône que celle du commit est refusée.
    expect(() => checkArchive(archive, { ...expected, signing: 'adhoc', icon: 'f'.repeat(64) })).toThrow('icône')
    // CFBundleVersion d'horodatage (celui de cargo-packager) : refusée, l'archive doit porter la version publiée.
    writeFileSync(join(app, 'Contents', 'Info.plist'), infoPlist({ CFBundleVersion: '20261206.222205' }))
    expect(() => checkArchive(pack('horodatee.tar.gz'), { ...expected, signing: 'adhoc' })).toThrow('CFBundleVersion 20261206.222205, 0.1.2 attendue')
    writeFileSync(join(app, 'Contents', 'Info.plist'), infoPlist({}))
    // Les avis sont exigés dans l'archive même : une app signée sans eux est refusée.
    rmSync(join(app, 'Contents', 'Resources', 'assets'), { recursive: true })
    expect(() => checkArchive(pack('sans-avis.tar.gz'), { ...expected, signing: 'adhoc' })).toThrow('assets/file-icons/LICENSE manquant')
  })

  test.skipIf(process.platform !== 'darwin')('une archive remplacée pendant ses contrôles : seuls les octets de l’instantané sont certifiés', () => {
    const { dir, pack, notices, icon } = fakeApp()
    const archive = pack('inser-aarch64-apple-darwin.tar.gz')
    const original = readFileSync(archive)
    const keep = join(dir, 'verifiee.tar.gz')
    const checked = withFakeTools({ FAKE_MUTATE: archive }, calls => {
      const result = checkArchive(archive, { version: '0.1.2', build: '0.1.2+abcdef0', signing: 'adhoc', notices, icon }, keep)
      expect(calls().some(line => line.startsWith('codesign --verify'))).toBe(true)
      return result
    })
    // Le fichier a changé sous les contrôles, le verdict décrit toujours les octets vérifiés.
    expect(readFileSync(archive, 'utf8')).toBe('remplacée')
    expect(checked.sha256).toBe(createHash('sha256').update(original).digest('hex'))
    expect(checked.size).toBe(original.length)
    expect(readFileSync(keep).equals(original)).toBe(true)
    // L'archive changée ne part jamais : la copie privée la refuse.
    expect(() => stageAsset(archive, checked, join(dir, 'envoi'))).toThrow('a changé depuis sa vérification')
    expect(existsSync(join(dir, 'envoi', basename(archive)))).toBe(false)
  }, FAKE_TOOLS_TIMEOUT_MS)

  test.skipIf(process.platform !== 'darwin')('à blanc, une archive Developer ID est vérifiée sans interroger Apple ; pour de vrai, avec', () => {
    const { dir, app, pack, notices, icon } = fakeApp()
    // Le ticket agrafé se lit localement : Contents/CodeResources.
    writeFileSync(join(app, 'Contents', 'CodeResources'), 'ticket')
    const archive = pack('developer-id.tar.gz')
    const details = join(dir, 'details.txt')
    writeFileSync(details, developerId)
    const expected = { version: '0.1.2', build: '0.1.2+abcdef0', notices, icon, signing: 'developer-id' as const, team: TEAM }
    withFakeTools({ FAKE_DETAILS: details, FAKE_ORIGIN: IDENTITY }, calls => {
      expect(checkArchive(archive, { ...expected, offline: true }).sha256).toBe(digestOf(archive))
      expect(calls().filter(line => !line.startsWith('codesign'))).toEqual([])
      // L'équipe configurée est exigée même à blanc.
      expect(() => checkArchive(archive, { ...expected, team: 'ZZZZZ99999', offline: true })).toThrow('équipe')
      expect(calls().filter(line => !line.startsWith('codesign'))).toEqual([])
      checkArchive(archive, expected)
      const online = calls().filter(line => !line.startsWith('codesign'))
      expect(online[0]).toStartWith('xcrun stapler validate')
      expect(online.some(line => line.startsWith('spctl --assess'))).toBe(true)
      expect(online.some(line => line.startsWith('syspolicy_check distribution'))).toBe(true)
    })
  }, FAKE_TOOLS_TIMEOUT_MS)

  test('à blanc, l’équipe attendue d’une archive Developer ID est celle configurée', () => {
    expect(cachedExpectation({ signing: 'developer-id', team: 'AAAAA11111' }, TEAM)).toEqual({ signing: 'developer-id', team: TEAM })
    expect(cachedExpectation({ signing: 'developer-id', team: 'AAAAA11111' })).toEqual({ signing: 'developer-id', team: 'AAAAA11111' })
    expect(cachedExpectation({ signing: 'developer-id' })).toEqual({ signing: 'developer-id' })
    expect(cachedExpectation({}, TEAM)).toEqual({ signing: 'adhoc' })
    // Identité configurée sans profil : son équipe prime sur celle du build.json.
    const configured = signingFrom({ INSER_SIGN_IDENTITY: 'Developer ID Application: Autre (ZZZZZ99999)' }).team
    expect(cachedExpectation({ signing: 'developer-id', team: TEAM }, configured)).toEqual({ signing: 'developer-id', team: 'ZZZZZ99999' })
  })

  test.skipIf(process.platform !== 'darwin')('à blanc sans profil de notarisation, une archive d’une autre équipe que l’identité configurée est refusée', () => {
    const { dir, app, pack, notices, icon } = fakeApp()
    writeFileSync(join(app, 'Contents', 'CodeResources'), 'ticket')
    const archive = pack('autre-equipe.tar.gz')
    const details = join(dir, 'details.txt')
    writeFileSync(details, developerId)
    // build.json prétend l'équipe signée ; l'identité configurée (sans profil) en désigne une autre.
    const configured = signingFrom({ INSER_SIGN_IDENTITY: 'Developer ID Application: Autre (ZZZZZ99999)' })
    expect(configured.signing).toBeUndefined()
    withFakeTools({ FAKE_DETAILS: details }, calls => {
      const expected = { version: '0.1.2', build: '0.1.2+abcdef0', notices, icon, offline: true, ...cachedExpectation({ signing: 'developer-id', team: TEAM }, configured.team) }
      expect(() => checkArchive(archive, expected)).toThrow('ZZZZZ99999 attendue')
      expect(calls().filter(line => !line.startsWith('codesign'))).toEqual([])
    })
  }, FAKE_TOOLS_TIMEOUT_MS)
})

describe('notarisation reprise ou refusée', () => {
  const ID = '2efe2717-52ef-43a5-96dc-0797e4ca1041'
  const record = { build: '0.1.2+abcdef0', target: MAC, cdhash: '0123456789abcdef0123456789abcdef01234567', id: ID, status: 'Submitted' }
  const signing = { identity: 'Developer ID Application: Exemple SAS (ABCDE12345)', team: 'ABCDE12345', profile: 'profil-de-test' }
  const folder = (text?: string) => {
    const out = mkdtempSync(join(scratch, 'notarisation-'))
    if (text !== undefined) writeFileSync(join(out, 'notarization.json'), text)
    return { out, app: join(out, 'absente', 'inser.app') }
  }

  test('un notarization.json illisible ou incomplet donne un diagnostic, jamais une nouvelle soumission muette', () => {
    const broken = folder('{"build": "0.1.2+abcdef0", ')
    expect(() => pendingNotarization(broken.out, record.build, broken.app)).toThrow(/notarization\.json illisible .*--rebuild/)
    const partial = folder(JSON.stringify({ ...record, id: 'pas-un-id', cdhash: undefined }))
    expect(() => pendingNotarization(partial.out, record.build, partial.app)).toThrow(/mal formé \(cdhash absent invalide, id "pas-un-id" invalide\).*notarytool history/)
    const array = folder('[]')
    expect(() => pendingNotarization(array.out, record.build, array.app)).toThrow('objet JSON attendu')
    expect(pendingNotarization(folder().out, record.build, folder().app)).toBeUndefined()
  })

  test('une soumission en cours dont l’app a disparu arrête tout ; close, archivée ou d’une autre build, elle laisse repartir', () => {
    const pending = folder(JSON.stringify(record))
    expect(() => pendingNotarization(pending.out, record.build, pending.app)).toThrow(/soumission 2efe2717.*\(Submitted\).*manque.*rien n'est renvoyé à Apple.*--rebuild/)
    const accepted = folder(JSON.stringify({ ...record, status: 'Accepted' }))
    expect(() => pendingNotarization(accepted.out, record.build, accepted.app)).toThrow('(Accepted)')
    const progress = folder(JSON.stringify({ ...record, status: 'In Progress' }))
    expect(() => pendingNotarization(progress.out, record.build, progress.app)).toThrow('(In Progress)')
    for (const status of ['Invalid', 'Rejected', 'Archived']) {
      const closed = folder(JSON.stringify({ ...record, status }))
      expect(pendingNotarization(closed.out, record.build, closed.app)).toBeUndefined()
    }
    const other = folder(JSON.stringify(record))
    expect(pendingNotarization(other.out, '0.1.2+1234567', other.app)).toBeUndefined()
  })

  test('un état inconnu du reçu arrête tout, sans nouvelle soumission ni reçu effacé', () => {
    for (const status of ['Mystère', 'accepted', 'invalid', 'Rejected ']) {
      const text = JSON.stringify({ ...record, status })
      const unknown = folder(text)
      expect(() => pendingNotarization(unknown.out, record.build, unknown.app)).toThrow(/état inconnu.*rien n'est renvoyé à Apple ni effacé.*notarytool history/)
      expect(readFileSync(join(unknown.out, 'notarization.json'), 'utf8')).toBe(text)
    }
  })

  test.skipIf(process.platform !== 'darwin')('reprise depuis l’ancien dossier commun : l’app au CDHash du reçu est retenue, sans rien effacer', () => {
    const { dir, app: legacy } = fakeApp()
    const signed = Bun.spawnSync(['/usr/bin/codesign', '--force', '--deep', '--sign', '-', legacy], { stdout: 'pipe', stderr: 'pipe' })
    expect(signed.exitCode).toBe(0)
    const details = join(dir, 'details.txt')
    writeFileSync(details, `CDHash=${record.cdhash}\n`)
    const text = JSON.stringify(record)
    const { out, app: versioned } = folder(text)
    withFakeTools({ FAKE_DETAILS: details }, () => {
      // L'app de la version manque (soumise avant les dossiers par version) : l'ancienne est reprise.
      expect(pendingNotarization(out, record.build, [versioned, legacy])).toEqual({ notarization: record, app: legacy })
      // Archived se reprend comme Accepted, depuis la même app.
      const archived = folder(JSON.stringify({ ...record, status: 'Archived' }))
      expect(pendingNotarization(archived.out, record.build, [archived.app, legacy])?.notarization.status).toBe('Accepted')
      // Les deux présentes et concordantes : celle de la version passe d'abord.
      mkdirSync(dirname(versioned), { recursive: true })
      Bun.spawnSync(['/bin/cp', '-R', legacy, versioned])
      expect(pendingNotarization(out, record.build, [versioned, legacy])?.app).toBe(versioned)
      rmSync(dirname(versioned), { recursive: true })
      // L'ancienne app porte une autre build (autre CDHash) : diagnostic, rien n'est renvoyé.
      const other = folder(JSON.stringify({ ...record, cdhash: 'f'.repeat(40) }))
      expect(() => pendingNotarization(other.out, record.build, [other.app, legacy])).toThrow(
        new RegExp(`${other.app.replace(/[.*+?^${}()|[\]\\]/g, '\\$&')} manque, ${legacy.replace(/[.*+?^${}()|[\]\\]/g, '\\$&')} a changé .*rien n'est renvoyé à Apple`),
      )
    })
    expect(existsSync(join(legacy, 'Contents', 'MacOS', 'inser'))).toBe(true)
    expect(readFileSync(join(out, 'notarization.json'), 'utf8')).toBe(text)
  }, FAKE_TOOLS_TIMEOUT_MS)

  test('une soumission plus récente de la même build que l’archive du cache est désignée ; close, archivée, d’une autre build ou la même, non', () => {
    const OLD = '99999999-8888-4777-8666-555555555555'
    for (const status of ['Submitted', 'In Progress', 'Accepted', 'Mystère']) {
      const pending = folder(JSON.stringify({ ...record, status }))
      expect(outstandingNotarization(pending.out, record.build, OLD)).toEqual({ ...record, status })
      // Un build.json sans soumission notée ne la masque pas non plus.
      expect(outstandingNotarization(pending.out, record.build, undefined)?.id).toBe(ID)
      // La soumission même de l'archive (interruption avant « Archived ») : rien en attente.
      expect(outstandingNotarization(pending.out, record.build, ID.toUpperCase())).toBeUndefined()
    }
    for (const status of ['Invalid', 'Rejected', 'Archived']) {
      expect(outstandingNotarization(folder(JSON.stringify({ ...record, status })).out, record.build, OLD)).toBeUndefined()
    }
    expect(outstandingNotarization(folder(JSON.stringify(record)).out, '0.1.2+1234567', OLD)).toBeUndefined()
    expect(outstandingNotarization(folder().out, record.build, OLD)).toBeUndefined()
    expect(() => outstandingNotarization(folder('{').out, record.build, OLD)).toThrow(/illisible.*notarytool history/)
  })

  test('un --rebuild interrompu après son envoi : l’archive précédente, saine, ne masque pas la nouvelle soumission', () => {
    const OLD = '99999999-8888-4777-8666-555555555555'
    const commit = 'abcdef0'.padEnd(40, '0')
    // L'archive Developer ID précédente et son build.json, intacts (taille et SHA-256 concordent).
    const cache = (receipt?: string) => {
      const { out } = folder(receipt)
      const archive = join(out, archiveName(MAC))
      writeFileSync(archive, 'archive précédente')
      const built = {
        version: '0.1.2',
        build: record.build,
        commit,
        target: MAC,
        archive: basename(archive),
        size: readFileSync(archive).length,
        sha256: digestOf(archive),
        embedsBuild: true,
        signing: 'developer-id',
        team: signing.team,
        notarization: OLD,
      }
      writeFileSync(join(out, 'build.json'), `${JSON.stringify(built, null, 2)}\n`)
      return { out, archive, built: JSON.stringify(built) }
    }
    const intact = (place: ReturnType<typeof cache>, receipt: string) => {
      expect(readFileSync(place.archive, 'utf8')).toBe('archive précédente')
      expect(JSON.stringify(JSON.parse(readFileSync(join(place.out, 'build.json'), 'utf8')))).toBe(place.built)
      expect(readFileSync(join(place.out, 'notarization.json'), 'utf8')).toBe(receipt)
    }
    withFakeTools({}, calls => {
      for (const status of ['Submitted', 'In Progress', 'Accepted']) {
        const receipt = JSON.stringify({ ...record, status })
        const place = cache(receipt)
        // Pour de vrai comme à blanc : le cache est écarté, sans rien vérifier ni demander à Apple.
        expect(cachedArchive(place.out, commit, '0.1.2', 'developer-id', signing.team, false)).toBeUndefined()
        expect(cachedArchive(place.out, commit, '0.1.2', 'any', signing.team, true)).toBeUndefined()
        intact(place, receipt)
        // buildApp reprend alors cette soumission-là : ici l'app signée manque, diagnostic, rien n'est renvoyé.
        expect(() => pendingNotarization(place.out, record.build, join(place.out, 'absente', 'inser.app'))).toThrow(`(${status})`)
      }
      // État inconnu à côté d'une archive saine : écartée, puis l'arrêt de pendingNotarization, reçu gardé.
      const unknown = JSON.stringify({ ...record, status: 'Mystère' })
      const odd = cache(unknown)
      expect(cachedArchive(odd.out, commit, '0.1.2', 'developer-id', signing.team, false)).toBeUndefined()
      expect(() => pendingNotarization(odd.out, record.build, join(odd.out, 'absente', 'inser.app'))).toThrow(/état inconnu.*rien n'est renvoyé à Apple ni effacé/)
      intact(odd, unknown)
      // Reçu illisible : pour de vrai, arrêt ; à blanc, archive écartée sans interroger Apple.
      const broken = cache('{"build": ')
      expect(() => cachedArchive(broken.out, commit, '0.1.2', 'developer-id', signing.team, false)).toThrow(/non reprise.*illisible/)
      expect(cachedArchive(broken.out, commit, '0.1.2', 'any', signing.team, true)).toBeUndefined()
      intact(broken, '{"build": ')
      expect(calls()).toEqual([])
    })
    // La soumission de l'archive même, une close ou celle d'une autre build : le cache passe ce
    // contrôle et va jusqu'aux avis du commit (factice ici, d'où l'échec de git show).
    for (const receipt of [
      { ...record, id: OLD, status: 'Accepted' },
      { ...record, id: OLD, status: 'Archived' },
      { ...record, status: 'Rejected' },
      { ...record, status: 'Archived' },
      { ...record, build: '0.1.2+1234567' },
    ]) {
      const place = cache(JSON.stringify(receipt))
      expect(() => cachedArchive(place.out, commit, '0.1.2', 'developer-id', signing.team, false)).toThrow(`git show ${commit}:`)
    }
    expect(() => cachedArchive(cache().out, commit, '0.1.2', 'developer-id', signing.team, false)).toThrow(`git show ${commit}:`)
  }, FAKE_TOOLS_TIMEOUT_MS)

  test('seul le reçu de la soumission archivée passe Archived ; celle d’un --rebuild concurrent reste en attente', () => {
    const OLD = '99999999-8888-4777-8666-555555555555'
    const archived = { ...record, id: OLD, status: 'Accepted' }
    const receipt = (out: string) => readFileSync(join(out, 'notarization.json'), 'utf8')
    // Un --rebuild concurrent a noté sa soumission pendant la vérification de l'archive précédente.
    for (const status of ['Submitted', 'In Progress', 'Accepted', 'Mystère']) {
      const newer = JSON.stringify({ ...record, status })
      const { out } = folder(newer)
      expect(archiveReceipt(out, archived)).toBe(false)
      expect(receipt(out)).toBe(newer)
      // La reprise de la soumission interrompue n'est pas masquée.
      expect(outstandingNotarization(out, record.build, OLD)?.id).toBe(ID)
    }
    // Même identifiant, mais autre build, cible ou CDHash : ce n'est pas ce reçu-là.
    for (const other of [{ build: '0.1.2+1234567' }, { target: 'x86_64-apple-darwin' }, { cdhash: 'f'.repeat(40) }]) {
      const text = JSON.stringify({ ...archived, ...other })
      const { out } = folder(text)
      expect(archiveReceipt(out, archived)).toBe(false)
      expect(receipt(out)).toBe(text)
    }
    // La même soumission pas encore acceptée, un reçu illisible ou absent : rien n'est écrit.
    for (const text of [JSON.stringify({ ...archived, status: 'Submitted' }), '{"build": ']) {
      const { out } = folder(text)
      expect(archiveReceipt(out, archived)).toBe(false)
      expect(receipt(out)).toBe(text)
    }
    const empty = folder()
    expect(archiveReceipt(empty.out, archived)).toBe(false)
    expect(existsSync(join(empty.out, 'notarization.json'))).toBe(false)
    // Le reçu même (identifiant comparé sans casse) : Archived, puis relance sans effet.
    const same = folder(JSON.stringify({ ...archived, id: OLD.toUpperCase() }))
    expect(archiveReceipt(same.out, archived)).toBe(true)
    const done = receipt(same.out)
    expect(JSON.parse(done)).toEqual({ ...archived, id: OLD.toUpperCase(), status: 'Archived' })
    expect(archiveReceipt(same.out, archived)).toBe(true)
    expect(receipt(same.out)).toBe(done)
    expect(outstandingNotarization(same.out, record.build, OLD)).toBeUndefined()
    // Aucun fichier temporaire laissé.
    expect(readdirSync(same.out)).toEqual(['notarization.json'])
  })

  test('un état inconnu rendu par notarytool info ne remplace pas le reçu et ne cherche aucun journal', () => {
    const text = JSON.stringify(record)
    const { out, app } = folder(text)
    const failed = withFakeTools({ FAKE_STATUS: 'Quarantined' }, calls => {
      let message = ''
      try {
        notarize(app, out, record.build, MAC, signing, { ...record })
      } catch (error) {
        message = (error as Error).message
      }
      expect(calls().map(line => line.split(' ').slice(0, 3).join(' '))).toEqual(['xcrun notarytool wait', 'xcrun notarytool info'])
      return message
    })
    expect(failed).toContain('état inconnu "Quarantined"')
    expect(failed).toContain(`xcrun notarytool info ${ID} --keychain-profile profil-de-test`)
    expect(readFileSync(join(out, 'notarization.json'), 'utf8')).toBe(text)
    // La relance retrouve la même soumission (app absente ici : diagnostic, aucune nouvelle).
    expect(() => pendingNotarization(out, record.build, app)).toThrow('(Submitted)')
  }, FAKE_TOOLS_TIMEOUT_MS)

  test.skipIf(process.platform !== 'darwin')('une nouvelle soumission garde le reçu précédent à côté, jamais écrasé', () => {
    const { dir, app } = fakeApp()
    const signed = Bun.spawnSync(['/usr/bin/codesign', '--force', '--deep', '--sign', '-', app], { stdout: 'pipe', stderr: 'pipe' })
    expect(signed.exitCode).toBe(0)
    const details = join(dir, 'details.txt')
    writeFileSync(details, `CDHash=${record.cdhash}\n`)
    const previous = JSON.stringify({ ...record, build: '0.1.2+1234567', status: 'Submitted' })
    const { out } = folder(previous)
    const NEW = '11111111-2222-4333-8444-555555555555'
    // Envoi refusé : le reçu précédent est déjà à l'abri, aucun nouveau n'est inventé.
    const refused = withFakeTools({ FAKE_DETAILS: details }, () => {
      try {
        notarize(app, out, record.build, MAC, signing, undefined)
      } catch (error) {
        return (error as Error).message
      }
      return ''
    })
    expect(refused).toContain('notarytool submit')
    expect(readFileSync(join(out, `notarization-${ID}.json`), 'utf8')).toBe(previous)
    expect(existsSync(join(out, 'notarization.json'))).toBe(false)
    // L'issue d'un envoi refusé est inconnue : rapprochement volontaire, ici aucune soumission chez Apple.
    expect(refused).toContain(`notarize-reconcile ${basename(out)} none`)
    expect(reconcileSubmission(out, 'none')).toContain('notarization-submitting-abandoned.json')

    // Un reçu de même identifiant déjà gardé n'est pas écrasé ; la nouvelle soumission est notée.
    writeFileSync(join(out, 'notarization.json'), previous.replace('Submitted', 'Invalid'))
    const rejected = withFakeTools({ FAKE_DETAILS: details, FAKE_SUBMIT: NEW, FAKE_STATUS: 'Rejected', FAKE_LOG: 'ok' }, calls => {
      try {
        notarize(app, out, record.build, MAC, signing, undefined)
      } catch (error) {
        expect(calls().some(line => line.startsWith('xcrun notarytool submit'))).toBe(true)
        return (error as Error).message
      }
      return ''
    })
    expect(rejected).toContain('Rejected, Accepted exigé')
    expect(readFileSync(join(out, `notarization-${ID}.json`), 'utf8')).toBe(previous)
    expect(readFileSync(join(out, `notarization-${ID}-1.json`), 'utf8')).toBe(previous.replace('Submitted', 'Invalid'))
    expect(JSON.parse(readFileSync(join(out, 'notarization.json'), 'utf8'))).toEqual({ ...record, id: NEW, status: 'Rejected' })
    expect(existsSync(join(out, `notarization-log-${NEW}.json`))).toBe(true)
    // Identifiant noté : plus aucun envoi d'issue inconnue.
    expect(existsSync(join(out, 'notarization-submitting.json'))).toBe(false)
  }, FAKE_TOOLS_TIMEOUT_MS)

  describe('envoi d’issue inconnue', () => {
    const NEW = '11111111-2222-4333-8444-555555555555'
    const MARKER = 'notarization-submitting.json'
    const signed = () => {
      const { dir, app } = fakeApp()
      const done = Bun.spawnSync(['/usr/bin/codesign', '--force', '--deep', '--sign', '-', app], { stdout: 'pipe', stderr: 'pipe' })
      expect(done.exitCode).toBe(0)
      const details = join(dir, 'details.txt')
      writeFileSync(details, `CDHash=${record.cdhash}\n`)
      // Le dossier d'une version, comme dist/vX.Y.Z.
      const out = join(mkdtempSync(join(scratch, 'incertain-')), 'v0.1.2')
      mkdirSync(out)
      return { app, details, out }
    }
    const attempt = (app: string, out: string) => {
      try {
        notarize(app, out, record.build, MAC, signing, undefined)
      } catch (error) {
        return (error as Error).message
      }
      return ''
    }
    const submits = (calls: string[]) => calls.filter(line => line.startsWith('xcrun notarytool submit')).length

    /** Le marqueur posé avant l'envoi : build, cible, CDHash et SHA-256 du zip gardé à côté. */
    const markerOf = (out: string) => {
      const marker = JSON.parse(readFileSync(join(out, MARKER), 'utf8'))
      expect(marker).toMatchObject({ build: record.build, target: MAC, cdhash: record.cdhash })
      expect(marker.sha256).toBe(digestOf(join(out, 'inser-notarize.zip')))
      expect(Number.isNaN(Date.parse(marker.started))).toBe(false)
      return marker
    }

    /** Aucun nouvel envoi ensuite, --rebuild compris (même chemin : pas de soumission en cours). */
    const blocked = (app: string, out: string, details: string) =>
      withFakeTools({ FAKE_DETAILS: details, FAKE_SUBMIT: NEW, FAKE_STATUS: 'Accepted' }, calls => {
        const again = attempt(app, out)
        expect(again).toMatch(/d'issue inconnue.*rien n'est renvoyé à Apple, même avec --rebuild.*notarytool history.*notarize-reconcile v0\.1\.2 <identifiant>/)
        expect(submits(calls())).toBe(0)
        return again
      })

    test.skipIf(process.platform !== 'darwin')('délai dépassé ou réponse sans identifiant : marqueur gardé, aucun renvoi', () => {
      for (const env of [{}, { FAKE_SUBMIT: 'pas-un-id' }]) {
        const { app, details, out } = signed()
        const failed = withFakeTools({ FAKE_DETAILS: details, ...env }, calls => {
          const message = attempt(app, out)
          expect(submits(calls())).toBe(1)
          return message
        })
        expect(failed).toContain(`${join(out, MARKER)} : envoi à Apple de ${record.build}`)
        expect(existsSync(join(out, 'notarization.json'))).toBe(false)
        const marker = markerOf(out)
        blocked(app, out, details)
        expect(JSON.parse(readFileSync(join(out, MARKER), 'utf8'))).toEqual(marker)
        expect(unsettledSubmission(out)).toContain('notarize-reconcile')
      }
    }, FAKE_TOOLS_TIMEOUT_MS)

    test.skipIf(process.platform !== 'darwin')('processus tué pendant l’envoi : le marqueur est déjà sur disque', () => {
      const { app, details, out } = signed()
      const child = join(mkdtempSync(join(scratch, 'envoi-script-')), 'envoi.ts')
      writeFileSync(
        child,
        [
          `import { notarize } from ${JSON.stringify(join(import.meta.dir, 'scripts-release.ts'))}`,
          `const [app, out] = process.argv.slice(2)`,
          `notarize(app, out, ${JSON.stringify(record.build)}, ${JSON.stringify(MAC)}, ${JSON.stringify(signing)}, undefined)`,
          `console.log('pas tué')`,
          '',
        ].join('\n'),
      )
      withFakeTools({ FAKE_DETAILS: details, FAKE_SUBMIT: 'kill' }, calls => {
        const killed = Bun.spawnSync([process.execPath, child, app, out], { stdout: 'pipe', stderr: 'ignore', env: { ...process.env } })
        expect(killed.signalCode).toBe('SIGKILL')
        expect(killed.stdout.toString()).not.toContain('pas tué')
        expect(submits(calls())).toBe(1)
      })
      markerOf(out)
      expect(existsSync(join(out, 'notarization.json'))).toBe(false)
      blocked(app, out, details)
    }, FAKE_TOOLS_TIMEOUT_MS)

    test.skipIf(process.platform !== 'darwin')('reçu non écrit : l’identifiant est rendu, le rapprochement le note sans le tenir pour accepté', () => {
      const { app, details, out } = signed()
      const failed = withFakeTools({ FAKE_DETAILS: details, FAKE_SUBMIT: NEW, FAKE_BLOCK: join(out, 'notarization.json') }, calls => {
        const message = attempt(app, out)
        expect(submits(calls())).toBe(1)
        return message
      })
      expect(failed).toContain(`soumission ${NEW} envoyée, mais`)
      expect(failed).toContain(`notarize-reconcile v0.1.2 ${NEW}`)
      markerOf(out)
      blocked(app, out, details)
      // Rapprochement : le reçu illisible est gardé à côté, la soumission notée Submitted, jamais Accepted.
      expect(() => reconcileSubmission(out, 'pas-un-id')).toThrow('identifiant de soumission')
      expect(reconcileSubmission(out, NEW)).toContain(`soumission ${NEW} notée Submitted`)
      expect(existsSync(join(out, 'notarization-illisible.json'))).toBe(true)
      expect(JSON.parse(readFileSync(join(out, 'notarization.json'), 'utf8'))).toEqual({ ...record, id: NEW, status: 'Submitted' })
      expect(existsSync(join(out, MARKER))).toBe(false)
      expect(() => reconcileSubmission(out, NEW)).toThrow('absent : aucun envoi à rapprocher')
      // La reprise demande l'état à Apple : un rejet reste un rejet, rien n'est renvoyé.
      const resumed = withFakeTools({ FAKE_DETAILS: details, FAKE_STATUS: 'Invalid', FAKE_LOG: 'ok' }, calls => {
        const found = pendingNotarization(out, record.build, app)
        expect(found?.notarization.id).toBe(NEW)
        let message = ''
        try {
          notarize(app, out, record.build, MAC, signing, found!.notarization)
        } catch (error) {
          message = (error as Error).message
        }
        expect(submits(calls())).toBe(0)
        return message
      })
      expect(resumed).toContain('Invalid, Accepted exigé')
    }, FAKE_TOOLS_TIMEOUT_MS)

    test('reçu écrit avant l’interruption : le marqueur est réglé ; une autre soumission n’est ni écrasée ni retenue', () => {
      const marker = { build: record.build, target: MAC, cdhash: record.cdhash, sha256: 'a'.repeat(64), started: '2026-12-15T10:00:00.000Z' }
      const place = (receipt?: object) => {
        const out = join(mkdtempSync(join(scratch, 'incertain-')), 'v0.1.2')
        mkdirSync(out)
        writeFileSync(join(out, MARKER), JSON.stringify(marker))
        if (receipt) writeFileSync(join(out, 'notarization.json'), JSON.stringify(receipt))
        return out
      }
      // Reçu de cet envoi : réglé, seul son identifiant est accepté au rapprochement.
      const settled = place({ ...record, id: NEW })
      expect(unsettledSubmission(settled)).toBeUndefined()
      expect(() => reconcileSubmission(settled, 'none')).toThrow(`note déjà la soumission ${NEW}`)
      expect(reconcileSubmission(settled, NEW.toUpperCase())).toContain('retiré')
      expect(readdirSync(settled)).toEqual(['notarization.json'])
      // Reçu d'une autre build : non réglé ; rapproché, ce reçu est gardé à côté, jamais écrasé.
      const other = { ...record, build: '0.1.1+1234567', status: 'Archived' }
      const older = place(other)
      expect(unsettledSubmission(older)).toContain("d'issue inconnue")
      expect(() => reconcileSubmission(older, ID)).toThrow(`note déjà ${ID} pour 0.1.1+1234567`)
      expect(reconcileSubmission(older, NEW)).toContain('Submitted')
      expect(JSON.parse(readFileSync(join(older, `notarization-${ID}.json`), 'utf8'))).toEqual(other)
      // Aucune soumission : marqueur gardé à côté, jamais par-dessus un précédent.
      const none = place()
      writeFileSync(join(none, 'notarization-submitting-abandoned.json'), 'précédent')
      expect(reconcileSubmission(none, 'none')).toContain('notarization-submitting-abandoned-1.json')
      expect(readFileSync(join(none, 'notarization-submitting-abandoned.json'), 'utf8')).toBe('précédent')
      expect(unsettledSubmission(none)).toBeUndefined()
      // Marqueur illisible : bloque, et ne se rattache à aucun identifiant.
      const broken = place()
      writeFileSync(join(broken, MARKER), '{')
      expect(unsettledSubmission(broken)).toContain('(marqueur illisible)')
      expect(() => reconcileSubmission(broken, NEW)).toThrow('ne peut pas y être rattachée')
      expect(existsSync(join(broken, MARKER))).toBe(true)
    })

    test('l’archive du cache n’est pas reprise tant qu’un envoi est d’issue inconnue ; à blanc, elle est écartée', () => {
      const out = join(mkdtempSync(join(scratch, 'incertain-')), 'v0.1.2')
      mkdirSync(out)
      const commit = 'abcdef0'.padEnd(40, '0')
      const archive = join(out, archiveName(MAC))
      writeFileSync(archive, 'archive précédente')
      const built = { version: '0.1.2', build: record.build, commit, target: MAC, archive: basename(archive), size: readFileSync(archive).length, sha256: digestOf(archive), embedsBuild: true, signing: 'developer-id', team: signing.team, notarization: ID }
      writeFileSync(join(out, 'build.json'), JSON.stringify(built))
      writeFileSync(join(out, MARKER), JSON.stringify({ build: record.build, target: MAC, cdhash: record.cdhash, sha256: 'a'.repeat(64), started: '2026-12-15T10:00:00.000Z' }))
      withFakeTools({}, calls => {
        expect(() => cachedArchive(out, commit, '0.1.2', 'developer-id', signing.team, false)).toThrow(/non reprise.*d'issue inconnue/)
        expect(cachedArchive(out, commit, '0.1.2', 'any', signing.team, true)).toBeUndefined()
        expect(calls()).toEqual([])
      })
      expect(readFileSync(archive, 'utf8')).toBe('archive précédente')
      expect(existsSync(join(out, MARKER))).toBe(true)
    }, FAKE_TOOLS_TIMEOUT_MS)

    test('notarize-reconcile : tag et choix exigés, sous le verrou des builds', () => {
      const dir = mkdtempSync(join(scratch, 'rapprochement-'))
      const out = outputsOf(dir, '0.1.2', 'developer-id').out
      mkdirSync(out, { recursive: true })
      writeFileSync(join(out, MARKER), JSON.stringify({ build: record.build, target: MAC, cdhash: record.cdhash, sha256: 'a'.repeat(64), started: '2026-12-15T10:00:00.000Z' }))
      const env = { PATH: '/usr/bin:/bin', INSER_RELEASE_DIR: dir }
      expect(release(['notarize-reconcile', 'v0.1.2'], env).said).toContain('usage : bun scripts-release.ts notarize-reconcile')
      expect(release(['notarize-reconcile', 'v0.1.2', NEW, '--dry-run'], env).code).toBe(1)
      expect(existsSync(join(out, MARKER))).toBe(true)
      const done = release(['notarize-reconcile', 'v0.1.2', NEW], env)
      expect(done.code).toBe(0)
      expect(done.said).toContain(`soumission ${NEW} notée Submitted`)
      expect(JSON.parse(readFileSync(join(out, 'notarization.json'), 'utf8'))).toEqual({ ...record, id: NEW })
      expect(readdirSync(join(dir, 'build-locks'))).toEqual([])
    })
  })

  test('un rejet sans journal récupéré ne renvoie pas à un ancien journal', () => {
    const { out, app } = folder()
    // Le journal d'un rejet précédent reste où il est, et n'est pas cité.
    writeFileSync(join(out, 'notarization-log.json'), '{"ancien": true}')
    const failed = withFakeTools({}, calls => {
      let message = ''
      try {
        notarize(app, out, record.build, MAC, signing, { ...record })
      } catch (error) {
        message = (error as Error).message
      }
      expect(calls().map(line => line.split(' ').slice(0, 3).join(' '))).toEqual(['xcrun notarytool wait', 'xcrun notarytool info', 'xcrun notarytool log'])
      return message
    })
    expect(failed).toContain('Invalid, Accepted exigé')
    expect(failed).toContain("journal d'Apple non récupéré (notarytool log, code 69 : réseau indisponible)")
    expect(failed).toContain(`xcrun notarytool log ${ID} --keychain-profile profil-de-test`)
    expect(failed).not.toContain('notarization-log')
    expect(existsSync(join(out, `notarization-log-${ID}.json`))).toBe(false)
    expect(existsSync(join(out, `notarization-log-${ID}.json.partial`))).toBe(false)
    expect(JSON.parse(readFileSync(join(out, 'notarization.json'), 'utf8')).status).toBe('Invalid')
    expect(readFileSync(join(out, 'notarization-log.json'), 'utf8')).toBe('{"ancien": true}')

    const fetched = withFakeTools({ FAKE_LOG: 'ok' }, () => {
      try {
        notarize(app, out, record.build, MAC, signing, { ...record })
      } catch (error) {
        return (error as Error).message
      }
      return ''
    })
    expect(fetched).toContain(`journal d'Apple : ${join(out, `notarization-log-${ID}.json`)}`)
    expect(JSON.parse(readFileSync(join(out, `notarization-log-${ID}.json`), 'utf8'))).toEqual({ issues: [] })
  }, FAKE_TOOLS_TIMEOUT_MS)
})

describe('une seule build à la fois', () => {
  const script = join(import.meta.dir, 'scripts-release.ts')
  // Une build simulée dans un autre processus : prend `dir`, puis le tient (`tenir`) jusqu'à être
  // tuée, ou note son passage dans `journal` (+pid, attente, -pid) avant de le libérer. Code 3 : refusée.
  const child = join(mkdtempSync(join(scratch, 'verrou-script-')), 'build.ts')
  writeFileSync(
    child,
    [
      `import { appendFileSync } from 'node:fs'`,
      `import { lockOutputs } from ${JSON.stringify(script)}`,
      `const [dir, mode, log] = process.argv.slice(2)`,
      `let unlock = () => {}`,
      `try { unlock = lockOutputs(dir) } catch (error) { console.log('occupé ' + error.message); process.exit(3) }`,
      `if (mode === 'tenir') { console.log('tenu'); await Bun.sleep(600_000) }`,
      `appendFileSync(log, '+' + process.pid + '\\n')`,
      `await Bun.sleep(150)`,
      `appendFileSync(log, '-' + process.pid + '\\n')`,
      `unlock()`,
      `console.log('fini')`,
      '',
    ].join('\n'),
  )
  const locks = (dir: string) => readdirSync(join(dir, 'build-locks'))

  /** Une build qui tient `dir`, une fois sa première ligne lue. */
  async function holder(dir: string) {
    const proc = Bun.spawn([process.execPath, child, dir, 'tenir'], { stdout: 'pipe', stderr: 'ignore' })
    const reader = proc.stdout.getReader()
    let said = ''
    while (!said.includes('\n')) {
      const { value, done } = await reader.read()
      if (done) break
      said += new TextDecoder().decode(value)
    }
    reader.releaseLock()
    return { proc, said: said.trim() }
  }

  test('un second --rebuild s’arrête avant tout envoi ; une build tuée ne bloque pas la suivante', async () => {
    const dir = mkdtempSync(join(scratch, 'verrou-'))
    const log = join(dir, 'journal')
    const first = await holder(dir)
    try {
      expect(first.said).toBe('tenu')
      // Dans ce processus comme dans un autre : refus qui nomme la build en cours, rien n'est inscrit.
      expect(() => lockOutputs(dir)).toThrow(new RegExp(`une autre build travaille .*\\(processus ${first.proc.pid}\\) : rien n'est compilé, signé ni envoyé`))
      const second = Bun.spawnSync([process.execPath, child, dir, 'tenir'], { stdout: 'pipe', stderr: 'ignore' })
      expect(second.exitCode).toBe(3)
      expect(second.stdout.toString()).toContain(`processus ${first.proc.pid}`)
      expect(locks(dir)).toHaveLength(1)
    } finally {
      first.proc.kill('SIGKILL')
      await first.proc.exited
    }
    // Build tuée (plantage, Ctrl-C) : son inscription reste ; la suivante la retire et passe.
    expect(locks(dir)).toEqual([expect.stringMatching(new RegExp(`^${first.proc.pid}-`))])
    const unlock = lockOutputs(dir)
    expect(locks(dir)).toEqual([expect.stringMatching(new RegExp(`^${process.pid}-`))])
    // Tenu ici : une autre build est refusée sans rien noter ; libéré (deux fois sans effet), elle passe.
    const busy = Bun.spawnSync([process.execPath, child, dir, 'passer', log], { stdout: 'pipe', stderr: 'ignore' })
    expect(busy.exitCode).toBe(3)
    expect(busy.stdout.toString()).toContain(`processus ${process.pid}`)
    expect(existsSync(log)).toBe(false)
    unlock()
    unlock()
    expect(locks(dir)).toEqual([])
    const after = Bun.spawnSync([process.execPath, child, dir, 'passer', log], { stdout: 'pipe', stderr: 'ignore' })
    expect(after.exitCode).toBe(0)
    expect(after.stdout.toString().trim()).toBe('fini')
    expect(locks(dir)).toEqual([])
    // Un fichier étranger dans le dossier n'est ni pris pour une build ni effacé.
    writeFileSync(join(dir, 'build-locks', 'notes.txt'), 'à garder\n')
    lockOutputs(dir)()
    expect(locks(dir)).toEqual(['notes.txt'])
  }, 30_000)

  test('des builds lancées ensemble ne travaillent jamais en même temps', async () => {
    const dir = mkdtempSync(join(scratch, 'verrou-'))
    const log = join(dir, 'journal')
    writeFileSync(log, '')
    const runs = Array.from({ length: 6 }, () => Bun.spawn([process.execPath, child, dir, 'passer', log], { stdout: 'ignore', stderr: 'ignore' }))
    const codes = await Promise.all(runs.map(proc => proc.exited))
    expect(codes.every(code => code === 0 || code === 3)).toBe(true)
    // Chaque passage est complet (+pid puis -pid) avant le suivant ; les autres sont refusés.
    const events = readFileSync(log, 'utf8').split('\n').filter(Boolean)
    let inside: string | undefined
    for (const event of events) {
      if (event.startsWith('+')) {
        expect(inside).toBeUndefined()
        inside = event.slice(1)
      } else {
        expect(event.slice(1)).toBe(inside ?? 'aucune build')
        inside = undefined
      }
    }
    expect(inside).toBeUndefined()
    expect(events.length).toBe(2 * codes.filter(code => code === 0).length)
    expect(locks(dir)).toEqual([])
  }, 30_000)

  describe('publish : choix du cache, vérification et copie privée sous le verrou', () => {
    type Built = ReturnType<Parameters<typeof selectAndStage>[1]>
    /** Une archive « du cache » dans `dir`/dist et ce que sa vérification en a retenu. */
    const cached = (dir: string): Built => {
      const out = join(dir, 'dist', 'v0.1.2')
      mkdirSync(out, { recursive: true })
      const archive = join(out, archiveName(MAC))
      writeFileSync(archive, 'archive du cache')
      return {
        version: '0.1.2',
        build: '0.1.2+abcdef0',
        commit: 'abcdef0'.padEnd(40, '0'),
        target: MAC,
        archive,
        size: readFileSync(archive).length,
        sha256: digestOf(archive),
        embedsBuild: true,
        signing: 'developer-id',
        team: 'ABCDE12345',
        notarization: '99999999-8888-4777-8666-555555555555',
      }
    }

    test('une build en cours arrête le choix avant toute lecture du cache, rien n’est copié', async () => {
      const dir = mkdtempSync(join(scratch, 'publication-'))
      const built = cached(dir)
      const first = await holder(dir)
      try {
        expect(first.said).toBe('tenu')
        let selected = false
        expect(() =>
          selectAndStage(
            dir,
            () => {
              selected = true
              return built
            },
            join(dir, 'envoi'),
          ),
        ).toThrow(new RegExp(`une autre build travaille .*\\(processus ${first.proc.pid}\\) : rien n'est compilé, signé ni envoyé`))
        expect(selected).toBe(false)
        expect(existsSync(join(dir, 'envoi'))).toBe(false)
        // L'inscription de la build en cours reste seule.
        expect(locks(dir)).toEqual([expect.stringMatching(new RegExp(`^${first.proc.pid}-`))])
      } finally {
        first.proc.kill('SIGKILL')
        await first.proc.exited
      }
    }, 30_000)

    test('un --rebuild lancé pendant le choix du cache s’arrête avant toute soumission ; libéré après la copie, il passe', () => {
      const dir = mkdtempSync(join(scratch, 'publication-'))
      const log = join(dir, 'journal')
      const built = cached(dir)
      let during: { code: number; said: string; locks: string[] } | undefined
      const { built: chosen, asset } = selectAndStage(
        dir,
        () => {
          // Reçus du cache lus : une build concurrente (ici simulée dans un autre processus) tente
          // de prendre la sortie pour soumettre une nouvelle archive.
          const rebuild = Bun.spawnSync([process.execPath, child, dir, 'passer', log], { stdout: 'pipe', stderr: 'ignore' })
          during = { code: rebuild.exitCode, said: rebuild.stdout.toString(), locks: locks(dir) }
          return built
        },
        join(dir, 'envoi'),
      )
      expect(during?.code).toBe(3)
      expect(during?.said).toContain(`processus ${process.pid}`)
      expect(during?.locks).toEqual([expect.stringMatching(new RegExp(`^${process.pid}-`))])
      // Rien de la build concurrente n'a commencé : ni passage noté, ni archive remplacée.
      expect(existsSync(log)).toBe(false)
      expect(chosen).toBe(built)
      expect(readFileSync(asset, 'utf8')).toBe('archive du cache')
      expect(digestOf(asset)).toBe(built.sha256)
      // Portée : la réservation s'arrête à la copie privée ; tag, release et catalogue ne la tiennent pas.
      expect(locks(dir)).toEqual([])
      const after = Bun.spawnSync([process.execPath, child, dir, 'passer', log], { stdout: 'pipe', stderr: 'ignore' })
      expect(after.exitCode).toBe(0)
      expect(readFileSync(log, 'utf8').split('\n').filter(Boolean)).toHaveLength(2)
      expect(locks(dir)).toEqual([])
    }, 30_000)

    test('refus du choix (à blanc ou pour de vrai) ou archive changée avant la copie : rien n’est copié et la réservation est libérée', () => {
      const dir = mkdtempSync(join(scratch, 'publication-'))
      const built = cached(dir)
      // Refus pendant le choix (cache refusé, archive ad hoc pour de vrai) : l'erreur passe telle quelle.
      expect(() =>
        selectAndStage(
          dir,
          () => {
            throw new Error('archive adhoc non notarisée')
          },
          join(dir, 'envoi'),
        ),
      ).toThrow('archive adhoc non notarisée')
      expect(locks(dir)).toEqual([])
      expect(existsSync(join(dir, 'envoi', archiveName(MAC)))).toBe(false)
      // Octets différents de ceux vérifiés : copie retirée, rien n'est envoyé, réservation libérée.
      expect(() => selectAndStage(dir, () => ({ ...built, sha256: 'b'.repeat(64) }), join(dir, 'envoi'))).toThrow('a changé depuis sa vérification')
      expect(locks(dir)).toEqual([])
      expect(existsSync(join(dir, 'envoi', archiveName(MAC)))).toBe(false)
      // Le choix ne reprend pas le verrou qu'il tient (une seconde prise échouerait dans ce processus).
      expect(() => selectAndStage(dir, () => (lockOutputs(dir), built), join(dir, 'autre'))).toThrow(`processus ${process.pid}`)
      expect(locks(dir)).toEqual([])
      // Puis la même publication passe.
      const { asset } = selectAndStage(dir, () => built, join(dir, 'envoi'))
      expect(digestOf(asset)).toBe(built.sha256)
      expect(locks(dir)).toEqual([])
    })
  })
})

describe('archive envoyée et dossiers de build', () => {
  test('la copie privée porte les octets vérifiés, sinon rien n’est envoyé', () => {
    const dir = mkdtempSync(join(scratch, 'envoi-'))
    const archive = join(dir, archiveName(MAC))
    writeFileSync(archive, 'octets vérifiés')
    const verified = { size: readFileSync(archive).length, sha256: digestOf(archive) }
    const staged = stageAsset(archive, verified, join(dir, 'privé'))
    expect(basename(staged)).toBe(archiveName(MAC))
    expect(digestOf(staged)).toBe(verified.sha256)
    // Une seconde copie au même endroit n'écrase rien.
    expect(() => stageAsset(archive, verified, join(dir, 'privé'))).toThrow()
    writeFileSync(archive, 'octets remplacés par une autre build')
    expect(() => stageAsset(archive, verified, join(dir, 'autre'))).toThrow('a changé depuis sa vérification')
    expect(existsSync(join(dir, 'autre', archiveName(MAC)))).toBe(false)
    expect(readFileSync(staged, 'utf8')).toBe('octets vérifiés')
  })

  test('l’asset retéléchargé est comparé au SHA-256 du catalogue', () => {
    const dir = mkdtempSync(join(scratch, 'telecharge-'))
    const path = join(dir, archiveName(MAC))
    writeFileSync(path, 'asset')
    expect(() => checkDownloaded(path, digestOf(path), 'v0.1.2', 'upload')).not.toThrow()
    expect(() => checkDownloaded(path, 'b'.repeat(64), 'v0.1.2', 'upload')).toThrow('sha256')
    expect(() => checkDownloaded(path, 'b'.repeat(64), 'v0.1.2', 'compare')).toThrow('déjà publique')
    expect(() => checkDownloaded(join(dir, 'absent'), 'b'.repeat(64), 'v0.1.2', 'compare')).toThrow('introuvable')
  })

  test('ad hoc et Developer ID ne partagent ni app empaquetée ni archive', () => {
    const adhoc = outputsOf('/r', '0.1.2', 'adhoc')
    const signed = outputsOf('/r', '0.1.2', 'developer-id')
    expect(signed).toEqual({ packager: '/r/packager/v0.1.2', out: '/r/dist/v0.1.2' })
    expect(adhoc).toEqual({ packager: '/r/packager-adhoc', out: '/r/adhoc/v0.1.2' })
  })

  test('chaque version Developer ID a son app : une autre build ne remplace pas celle d’une soumission en attente', () => {
    const first = outputsOf('/r', '0.1.2', 'developer-id')
    const second = outputsOf('/r', '0.1.3', 'developer-id')
    expect(first.packager).not.toBe(second.packager)
    expect(first.out).not.toBe(second.out)
    // L'ancien dossier commun, seulement relu pour reprendre, n'est celui d'aucune version.
    expect(legacyApp('/r')).toBe('/r/packager/inser.app')
    for (const version of ['0.1.2', '0.1.3']) expect(join(outputsOf('/r', version, 'developer-id').packager, 'inser.app')).not.toBe(legacyApp('/r'))
  })
})

// DEV-INS-6 : inser.app porte l'icône Retina du dépôt telle quelle et CFBundleVersion = la version
// publiée, posés et vérifiés avant la signature. Fixtures jetables : ni cargo-packager, ni codesign.
describe('bundle macOS : icône Retina et CFBundleVersion', () => {
  const root = import.meta.dir

  test('Packager.toml déclare l’icône .icns du dépôt, complète en Retina, sans retirer celles de Windows', () => {
    const config = Bun.TOML.parse(readFileSync(join(root, 'packaging', 'Packager.toml'), 'utf8'))
    const icons = config.icons as string[]
    expect(BUNDLE_ICON).toBe('assets/icons/icon.icns')
    expect(icons).toContain(`../${BUNDLE_ICON}`)
    for (const kept of ['../assets/icons/icon.ico', '../assets/icons/128x128.png', '../assets/icons/64x64.png']) expect(icons).toContain(kept)
    expect(config.formats).toEqual(['nsis', 'wix'])
    for (const icon of icons) expect(existsSync(join(root, 'packaging', icon))).toBe(true)
    // La copie exacte de la ressource officielle (aucune image refaite ni étirée).
    expect(icnsDigest(readFileSync(join(root, BUNDLE_ICON)), BUNDLE_ICON)).toBe('b78d2cce0a2f6acf551fd6be79ec827d63dfa2ceaa637e3eac58afe2fabcebf8')
  })

  test('un .icns sans 1024 px, sans une taille Retina, tronqué ou d’un autre format est refusé', () => {
    const full = fakeIcns()
    expect(icnsDigest(full, 'x')).toBe(createHash('sha256').update(full).digest('hex'))
    // Un .icns que cargo-packager tire des PNG 128 et 64 : ni 1024, ni @2x.
    expect(() => icnsDigest(fakeIcns(['ic07', 'icp6']), 'x')).toThrow(/ic10 \(1024 px\).*manquante/)
    for (const missing of RETINA) {
      expect(() => icnsDigest(fakeIcns(RETINA.filter(type => type !== missing)), 'x')).toThrow(`${missing} `)
    }
    expect(() => icnsDigest(full.subarray(0, full.length - 3), 'x')).toThrow('taille')
    const lying = Buffer.from(full)
    lying.writeUInt32BE(4, 12)
    expect(() => icnsDigest(lying, 'x')).toThrow('entrée')
    expect(() => icnsDigest(readFileSync(join(root, 'assets', 'icons', '128x128.png')), 'x')).toThrow('pas un .icns')
    expect(() => icnsDigest(Buffer.alloc(0), 'x')).toThrow('pas un .icns')
  })

  test('les intitulés Retina ne suffisent pas si les pixels annoncés sont faux', () => {
    const wrong = Buffer.from(readFileSync(join(import.meta.dir, BUNDLE_ICON)))
    const at = wrong.indexOf('ic10')
    expect(at).toBeGreaterThan(0)
    wrong.writeUInt32BE(64, at + 24)
    expect(() => icnsDigest(wrong, 'x')).toThrow(/ic10.*1024/)
    expect(() => icnsDigest(fakeIcns([...RETINA, 'ic10']), 'x')).toThrow(/ic10.*double/)
  })

  test('CFBundleVersion : la version publiée X.Y.Z, jamais une date ni une build +sha', () => {
    expect(bundleVersion('0.1.3')).toBe('0.1.3')
    expect(bundleVersion('12.0.40')).toBe('12.0.40')
    for (const refused of ['0.1.3+58cf9fc', '20261206.222205', '0.1.3-beta.1', '0.1', '01.2.3', '']) {
      expect(() => bundleVersion(refused)).toThrow('X.Y.Z')
    }
  })

  /** Ce que cargo-packager laisse : Info.plist horodaté, icône déclarée sous Resources. */
  function packaged(fields: Record<string, string>, bundled: Buffer | undefined, name = 'inser.icns') {
    const app = join(mkdtempSync(join(scratch, 'bundle-')), 'inser.app')
    mkdirSync(join(app, 'Contents', 'Resources'), { recursive: true })
    writeFileSync(join(app, 'Contents', 'Info.plist'), infoPlist({ CFBundleShortVersionString: '0.1.3', CFBundleVersion: '20261206.222205', ...fields }))
    if (bundled) writeFileSync(join(app, 'Contents', 'Resources', name), bundled)
    return app
  }
  const plistKey = (app: string, key: string) => {
    const read = Bun.spawnSync(['/usr/bin/plutil', '-extract', key, 'raw', '-o', '-', join(app, 'Contents', 'Info.plist')])
    return read.exitCode === 0 ? read.stdout.toString().trim() : undefined
  }

  test.skipIf(process.platform !== 'darwin')('avant signature : CFBundleVersion posée à la version, icône du commit retrouvée octet pour octet', () => {
    const icon = fakeIcns()
    const app = packaged({}, icon)
    prepareBundle(app, '0.1.3', icon)
    expect(plistKey(app, 'CFBundleName')).toBe('Inser')
    expect(plistKey(app, 'CFBundleDisplayName')).toBe('Inser')
    expect(plistKey(app, 'CFBundleVersion')).toBe('0.1.3')
    expect(plistKey(app, 'CFBundleShortVersionString')).toBe('0.1.3')
    expect(readFileSync(join(app, 'Contents', 'Resources', 'inser.icns')).equals(icon)).toBe(true)
    // Rejouée (reprise après interruption), elle donne le même résultat.
    prepareBundle(app, '0.1.3', icon)
    expect(plistKey(app, 'CFBundleVersion')).toBe('0.1.3')
    // CFBundleIconFile sans extension : macOS ajoute .icns.
    const bare = packaged({ CFBundleIconFile: 'inser' }, icon)
    prepareBundle(bare, '0.1.3', icon)
    expect(plistKey(bare, 'CFBundleVersion')).toBe('0.1.3')
  })

  test.skipIf(process.platform !== 'darwin')('avant signature : icône régénérée, absente, non déclarée ou version discordante arrêtent la build, Info.plist intact', () => {
    const icon = fakeIcns()
    const refused = (app: string, version: string, message: string | RegExp) => {
      const before = readFileSync(join(app, 'Contents', 'Info.plist'), 'utf8')
      expect(() => prepareBundle(app, version, icon)).toThrow(message)
      expect(readFileSync(join(app, 'Contents', 'Info.plist'), 'utf8')).toBe(before)
    }
    for (const key of ['CFBundleName', 'CFBundleDisplayName']) {
      refused(packaged({ [key]: 'inser' }, icon), '0.1.3', key)
    }
    // cargo-packager a refait l'icône depuis les PNG : autres octets.
    refused(packaged({}, fakeIcns(['ic07', 'icp6'])), '0.1.3', /icône .*inser\.icns.*n'est pas assets\/icons\/icon\.icns du commit/)
    refused(packaged({}, fakeIcns(RETINA, 'autre')), '0.1.3', "n'est pas assets/icons/icon.icns du commit")
    refused(packaged({}, undefined), '0.1.3', /icône .*inser\.icns manquante/)
    refused(packaged({ CFBundleIconFile: '' }, icon), '0.1.3', 'CFBundleIconFile absent')
    refused(packaged({ CFBundleIconFile: '../../x.icns' }, icon), '0.1.3', 'CFBundleIconFile')
    refused(packaged({}, icon), '0.1.4', 'CFBundleShortVersionString 0.1.3, 0.1.4 attendue')
    refused(packaged({}, icon), '0.1.3+58cf9fc', 'X.Y.Z')
    // L'icône attendue elle-même incomplète : refusée avant de toucher au bundle.
    const alias = packaged({}, icon)
    const resource = join(alias, 'Contents', 'Resources', 'inser.icns')
    rmSync(resource)
    const elsewhere = join(alias, 'copy.icns')
    writeFileSync(elsewhere, icon)
    symlinkSync(elsewhere, resource)
    refused(alias, '0.1.3', /icône .*inser\.icns.*manquante/)
    const partial = packaged({}, fakeIcns(['ic07']))
    const before = readFileSync(join(partial, 'Contents', 'Info.plist'), 'utf8')
    expect(() => prepareBundle(partial, '0.1.3', fakeIcns(['ic07']))).toThrow('ic10 (1024 px)')
    expect(readFileSync(join(partial, 'Contents', 'Info.plist'), 'utf8')).toBe(before)
  })

  test('build : version et icône du commit lues avant compilation, bundle préparé après les avis et avant toute signature', () => {
    const source = readFileSync(join(root, 'scripts-release.ts'), 'utf8')
    const body = source.slice(source.indexOf('function buildLocked('), source.indexOf('const accepted = signing ? notarize('))
    const at = (needle: string) => {
      const index = body.indexOf(needle)
      expect(index).toBeGreaterThan(-1)
      return index
    }
    expect(at('blobAt(commit, BUNDLE_ICON)')).toBeLessThan(at("run(['cargo', 'build'"))
    expect(at("run(['cargo', 'packager'")).toBeLessThan(at('copyNotices(app)'))
    expect(at('copyNotices(app)')).toBeLessThan(at('prepareBundle(app, version, iconBytes)'))
    expect(at('prepareBundle(app, version, iconBytes)')).toBeLessThan(at("run(['xattr', '-cr', app])"))
    expect(at('prepareBundle(app, version, iconBytes)')).toBeLessThan(at("'codesign', '--force'"))
  })
})

describe('worktree de build', () => {
  /** Un dépôt à deux commits, et l'emplacement du worktree de build. */
  function repository() {
    const dir = mkdtempSync(join(scratch, 'tree-'))
    const work = join(dir, 'depot')
    mkdirSync(work)
    git(['init', '--quiet', '--initial-branch', 'main'], work)
    writeFileSync(join(work, '.gitignore'), '/target-release\n')
    mkdirSync(join(work, 'packaging'))
    writeFileSync(join(work, 'packaging', 'Packager.toml'), 'version = "0.1.0"\n')
    git(['add', '.'], work)
    git(['commit', '--quiet', '-m', 'premier'], work)
    const first = git(['rev-parse', 'HEAD'], work).trim()
    writeFileSync(join(work, 'packaging', 'Packager.toml'), 'version = "0.1.1"\n')
    git(['commit', '--quiet', '-am', 'second'], work)
    const second = git(['rev-parse', 'HEAD'], work).trim()
    return { work, first, second, tree: join(work, 'target-release', 'tree') }
  }
  const listed = (work: string) => git(['worktree', 'list', '--porcelain'], work)

  test('créé puis déplacé de commit en commit, sa configuration retirée', () => {
    const repo = repository()
    prepareTree(repo.first, repo.tree, repo.work)
    expect(git(['rev-parse', 'HEAD'], repo.tree).trim()).toBe(repo.first)
    // La configuration que buildApp y laisse après une interruption est la seule retirée d'office.
    writeFileSync(join(repo.tree, 'packaging', 'inser-release.packager.json'), '{}')
    prepareTree(repo.second, repo.tree, repo.work)
    expect(git(['rev-parse', 'HEAD'], repo.tree).trim()).toBe(repo.second)
    expect(existsSync(join(repo.tree, 'packaging', 'inser-release.packager.json'))).toBe(false)
  })

  test('un travail trouvé dans le worktree arrête tout, sans rien supprimer', () => {
    const repo = repository()
    prepareTree(repo.first, repo.tree, repo.work)
    writeFileSync(join(repo.tree, 'packaging', 'Packager.toml'), 'version = "travail"\n')
    expect(() => prepareTree(repo.second, repo.tree, repo.work)).toThrow(/porte des changements .*Packager\.toml.*rien n'est supprimé/)
    expect(readFileSync(join(repo.tree, 'packaging', 'Packager.toml'), 'utf8')).toBe('version = "travail"\n')
    expect(git(['rev-parse', 'HEAD'], repo.tree).trim()).toBe(repo.first)
    git(['checkout', '--quiet', '--', 'packaging/Packager.toml'], repo.tree)
    writeFileSync(join(repo.tree, 'notes.txt'), 'à garder\n')
    expect(() => prepareTree(repo.second, repo.tree, repo.work)).toThrow('notes.txt')
    expect(readFileSync(join(repo.tree, 'notes.txt'), 'utf8')).toBe('à garder\n')
  })

  test('un dossier inconnu à sa place est gardé ; une inscription disparue est reprise sans élaguer les autres', () => {
    const repo = repository()
    mkdirSync(repo.tree, { recursive: true })
    writeFileSync(join(repo.tree, 'inconnu.txt'), 'à garder\n')
    expect(() => prepareTree(repo.first, repo.tree, repo.work)).toThrow("existe sans être un worktree de ce dépôt")
    expect(readFileSync(join(repo.tree, 'inconnu.txt'), 'utf8')).toBe('à garder\n')
    rmSync(join(repo.tree, 'inconnu.txt'))

    // Un autre worktree disparu, que `git worktree prune` effacerait : son inscription reste.
    const other = join(dirname(repo.work), 'autre')
    git(['worktree', 'add', '--quiet', '--detach', other, repo.first], repo.work)
    rmSync(other, { recursive: true })
    prepareTree(repo.first, repo.tree, repo.work)
    rmSync(repo.tree, { recursive: true })
    prepareTree(repo.second, repo.tree, repo.work)
    expect(git(['rev-parse', 'HEAD'], repo.tree).trim()).toBe(repo.second)
    expect(listed(repo.work)).toContain(`worktree ${realpathSync(dirname(repo.work))}/autre`)
  })
})

describe('reprise du tag annoté', () => {
  /** Un origin nu et un clone avec deux commits : `first` et `second` (le HEAD publié). */
  function repositories() {
    const dir = mkdtempSync(join(scratch, 'tags-'))
    const bare = join(dir, 'origin.git')
    git(['init', '--quiet', '--bare', '--initial-branch', 'main', bare], dir)
    const work = join(dir, 'work')
    git(['clone', '--quiet', bare, work], dir)
    writeFileSync(join(work, 'a'), '1\n')
    git(['add', 'a'], work)
    git(['commit', '--quiet', '-m', 'premier'], work)
    const first = git(['rev-parse', 'HEAD'], work).trim()
    writeFileSync(join(work, 'a'), '2\n')
    git(['commit', '--quiet', '-am', 'second'], work)
    const second = git(['rev-parse', 'HEAD'], work).trim()
    git(['push', '--quiet', 'origin', 'HEAD:main'], work)
    let clones = 0
    const fresh = () => {
      const other = join(dir, `clone-${clones++}`)
      git(['clone', '--quiet', '--no-tags', bare, other], dir)
      return other
    }
    const remoteObject = (tag: string) => git(['rev-parse', `refs/tags/${tag}`], bare).trim()
    return { bare, work, first, second, fresh, remoteObject }
  }

  test('ls-remote est lu avec ses deux motifs : la ligne ^{} donne le commit d’un tag annoté', () => {
    const sha = (c: string) => c.repeat(40)
    const annotated = `${sha('a')}\trefs/tags/v0.1.2\n${sha('b')}\trefs/tags/v0.1.2^{}\n`
    expect(parseRemoteTag(annotated, 'v0.1.2')).toEqual({ object: sha('a'), peeled: sha('b') })
    expect(parseRemoteTag(`${sha('c')}\trefs/tags/v0.1.2\n`, 'v0.1.2')).toEqual({ object: sha('c') })
    expect(parseRemoteTag(`${sha('d')}\trefs/tags/v0.1.20\n${sha('e')}\trefs/tags/v0.1.20^{}\n`, 'v0.1.2')).toBeUndefined()
    expect(parseRemoteTag('', 'v0.1.2')).toBeUndefined()
    expect(() => refuseRemoteTag({ object: sha('c') }, 'v0.1.2', sha('c'))).toThrow('pas annoté')
    expect(() => refuseRemoteTag({ object: sha('a'), peeled: sha('b') }, 'v0.1.2', sha('c'))).toThrow('pas sur HEAD')
    expect(() => refuseRemoteTag({ object: sha('a'), peeled: sha('b') }, 'v0.1.2', sha('b'))).not.toThrow()
  })

  test('posé puis poussé, puis repris sans rien réécrire', () => {
    const repo = repositories()
    pushTag('v0.1.2', repo.second, repo.work)
    expect(remoteTag('v0.1.2', repo.work)).toEqual({ object: repo.remoteObject('v0.1.2'), peeled: repo.second })
    expect(git(['cat-file', '-t', 'refs/tags/v0.1.2'], repo.bare).trim()).toBe('tag')
    const object = repo.remoteObject('v0.1.2')
    // Relance après une interruption : rien ne bouge.
    pushTag('v0.1.2', repo.second, repo.work)
    expect(repo.remoteObject('v0.1.2')).toBe(object)
  })

  test('interrompu avant l’envoi : le tag local est poussé', () => {
    const repo = repositories()
    git(['tag', '--annotate', 'v0.1.2', '--message', 'inser v0.1.2', repo.second], repo.work)
    expect(remoteTag('v0.1.2', repo.work)).toBeUndefined()
    pushTag('v0.1.2', repo.second, repo.work)
    expect(remoteTag('v0.1.2', repo.work)?.peeled).toBe(repo.second)
  })

  test('déjà sur origin, absent ici : rapatrié, pas recréé', () => {
    const repo = repositories()
    pushTag('v0.1.2', repo.second, repo.work)
    const object = repo.remoteObject('v0.1.2')
    const other = repo.fresh()
    pushTag('v0.1.2', repo.second, other)
    expect(git(['rev-parse', 'refs/tags/v0.1.2'], other).trim()).toBe(object)
    expect(repo.remoteObject('v0.1.2')).toBe(object)
  })

  test('un autre tag annoté local sur le même commit : celui d’origin est gardé', () => {
    const repo = repositories()
    pushTag('v0.1.2', repo.second, repo.work)
    const object = repo.remoteObject('v0.1.2')
    const other = repo.fresh()
    git(['tag', '--annotate', 'v0.1.2', '--message', 'autre message', repo.second], other)
    pushTag('v0.1.2', repo.second, other)
    expect(repo.remoteObject('v0.1.2')).toBe(object)
  })

  test('un tag d’origin ailleurs ou léger, ou un tag local ailleurs, est refusé sans rien réécrire', () => {
    const repo = repositories()
    git(['tag', '--annotate', 'v0.1.2', '--message', 'ailleurs', repo.first], repo.work)
    expect(() => pushTag('v0.1.2', repo.second, repo.work)).toThrow('pas sur HEAD')
    expect(remoteTag('v0.1.2', repo.work)).toBeUndefined()
    git(['push', '--quiet', 'origin', 'refs/tags/v0.1.2'], repo.work)
    const object = repo.remoteObject('v0.1.2')
    expect(() => pushTag('v0.1.2', repo.second, repo.fresh())).toThrow("d'origin est sur")
    expect(repo.remoteObject('v0.1.2')).toBe(object)

    // Tags légers posés par update-ref : `git tag` peut exiger un message selon l'environnement.
    git(['update-ref', 'refs/tags/v0.1.3', repo.second], repo.work)
    git(['push', '--quiet', 'origin', 'refs/tags/v0.1.3'], repo.work)
    expect(() => pushTag('v0.1.3', repo.second, repo.fresh())).toThrow('pas annoté')
    expect(git(['cat-file', '-t', 'refs/tags/v0.1.3'], repo.bare).trim()).toBe('commit')
    // Léger ici seulement : refusé avant tout envoi.
    const local = repo.fresh()
    git(['update-ref', 'refs/tags/v0.1.4', repo.second], local)
    expect(() => pushTag('v0.1.4', repo.second, local)).toThrow('pas annoté')
    expect(remoteTag('v0.1.4', local)).toBeUndefined()
  })

  test('la vérification d’avant notarisation refuse ce que pushTag refuserait, sans rien envoyer', () => {
    const repo = repositories()
    expect(() => refuseTags('v0.1.2', repo.second, repo.work)).not.toThrow()
    // Léger ici seulement : refusé avant toute build, même à blanc.
    git(['update-ref', 'refs/tags/v0.1.2', repo.second], repo.work)
    expect(() => refuseTags('v0.1.2', repo.second, repo.work)).toThrow("local n'est pas annoté")
    expect(remoteTag('v0.1.2', repo.work)).toBeUndefined()
    git(['update-ref', '-d', 'refs/tags/v0.1.2'], repo.work)
    git(['tag', '--annotate', 'v0.1.2', '--message', 'inser v0.1.2', repo.first], repo.work)
    expect(() => refuseTags('v0.1.2', repo.second, repo.work)).toThrow('pas sur HEAD')
    git(['tag', '-d', 'v0.1.2'], repo.work)
    git(['tag', '--annotate', 'v0.1.2', '--message', 'inser v0.1.2', repo.second], repo.work)
    expect(() => refuseTags('v0.1.2', repo.second, repo.work)).not.toThrow()
    // Léger sur origin seulement.
    const other = repo.fresh()
    git(['update-ref', 'refs/tags/v0.1.5', repo.second], other)
    git(['push', '--quiet', 'origin', 'refs/tags/v0.1.5'], other)
    expect(() => refuseTags('v0.1.5', repo.second, repo.fresh())).toThrow("d'origin n'est pas annoté")
    expect(remoteTag('v0.1.2', repo.work)).toBeUndefined()
  })
})

describe('release GitHub', () => {
  const asset = archiveName(MAC)

  test('créée, complétée en brouillon ; publique, seulement comparée, jamais réécrite', () => {
    expect(releasePlan(undefined, asset)).toBe('create')
    expect(releasePlan({ isDraft: true, assets: [] }, asset)).toBe('upload')
    expect(releasePlan({ isDraft: true, assets: [{ name: asset }] }, asset)).toBe('upload')
    expect(releasePlan({ isDraft: false, assets: [{ name: asset }] }, asset)).toBe('compare')
    expect(() => releasePlan({ isDraft: false, assets: [{ name: 'autre.tar.gz' }] }, asset)).toThrow('ni réécrite')
  })
})

describe('commandes refusées avant tout envoi', () => {
  // Sans cargo dans PATH : un refus manqué ne lancerait pas de compilation.
  const offline = { PATH: '/usr/bin:/bin', INSER_SIGN_IDENTITY: '', INSER_NOTARY_PROFILE: '' }

  test('publish réel sans signature Developer ID configurée', () => {
    const refused = release(['publish', 'v0.1.2'], offline)
    expect(refused.code).toBe(1)
    expect(refused.said).toContain('signature Developer ID non configurée')
    expect(refused.said).toContain('INSER_SIGN_IDENTITY absente')
    const adhoc = release(['publish', 'v0.1.2'], { ...offline, INSER_SIGN_IDENTITY: '-', INSER_NOTARY_PROFILE: 'p' })
    expect(adhoc.code).toBe(1)
    expect(adhoc.said).toContain('ni ad hoc')
  })

  test('build --notarize sans configuration, ou à blanc, et option inconnue', () => {
    const missing = release(['build', '--notarize'], offline)
    expect(missing.code).toBe(1)
    expect(missing.said).toContain('build --notarize : INSER_SIGN_IDENTITY absente')
    const dry = release(['build', '--notarize', '--dry-run'], offline)
    expect(dry.code).toBe(1)
    expect(dry.said).toContain('n’envoie rien à Apple')
    const unknown = release(['build', '--sign'], offline)
    expect(unknown.code).toBe(1)
    expect(unknown.said).toContain('option inconnue --sign')
    expect(existsSync(join(releaseDir, 'tree'))).toBe(false)
    expect(existsSync(join(releaseDir, 'dist', 'v0.1.2'))).toBe(false)
    expect(existsSync(join(releaseDir, 'adhoc', 'v0.1.2'))).toBe(false)
  })
})

// DEV-INS-5 : GitHub y est un double (`Get`), l'horloge une horloge simulée ; aucun réseau, aucun jeton.
describe('fraîcheur des catalogues servis', () => {
  const fresh = signCatalog([entry('0.1.1'), entry('0.1.0')], own.privateKey)
  const old = signCatalog([entry('0.1.0')], own.privateKey)
  const at = catalogAddresses(CHANNELS.latest)

  /** Un double de GitHub : une réponse (ou une suite) par adresse, 404 sinon ; les demandes notées. */
  function github(replies: Record<string, Reply | Reply[] | Error>) {
    const asked: { url: string; headers: Record<string, string> }[] = []
    const get: Get = async (url, headers) => {
      asked.push({ url, headers })
      const reply = replies[url]
      if (reply instanceof Error) throw reply
      if (Array.isArray(reply)) return reply.shift() ?? { status: 0, error: 'plus de réponse prévue' }
      return reply ?? { status: 404 }
    }
    return { get, asked }
  }

  function clock() {
    let now = 0
    const slept: number[] = []
    return { now: () => now, sleep: async (ms: number) => void (slept.push(ms), (now += ms)), slept }
  }

  test('les anciens clients et --legacy lisent l’origine (API GitHub) puis le CDN, sans jeton', () => {
    expect(at.origin).toBe('https://api.github.com/repos/makescape/inser-releases/contents/inser-catalog-latest.json?ref=main')
    expect(at.cache).toBe('https://raw.githubusercontent.com/makescape/inser-releases/main/inser-catalog-latest.json')
    expect(catalogAddresses(CHANNELS.stable).origin).toEndWith('/contents/inser-catalog.json?ref=main')
    expect(ORIGIN_HEADERS.Accept).toBe('application/vnd.github.raw+json')
    expect(ORIGIN_HEADERS['X-GitHub-Api-Version']).toBe('2022-11-28')
    expect(Object.keys(ORIGIN_HEADERS).map(name => name.toLowerCase())).not.toContain('authorization')
  })

  test('un catalogue servi se compare par son enveloppe signée', () => {
    expect(servedState(fresh, fresh)).toBe('same')
    expect(servedState(fresh, `${fresh.trim()}\n\n`)).toBe('same')
    expect(servedState(fresh, old)).toBe('stale')
    expect(servedState(fresh, '<html>limite</html>')).toBe('stale')
    expect(servedState(fresh, undefined)).toBe('absent')
  })

  test('Retry-After et une limite d’API épuisée donnent le délai demandé, rien d’autre', () => {
    const now = 1_700_000_000_000
    const headers = (values: Record<string, string>) => new Headers(values)
    expect(requestedDelay(headers({ 'retry-after': '20' }), now)).toBe(20_000)
    expect(requestedDelay(headers({ 'retry-after': new Date(now + 90_000).toUTCString() }), now)).toBe(90_000)
    expect(requestedDelay(headers({ 'retry-after': '20', 'x-ratelimit-remaining': '0', 'x-ratelimit-reset': `${now / 1000 + 600}` }), now)).toBe(20_000)
    expect(requestedDelay(headers({ 'x-ratelimit-remaining': '0', 'x-ratelimit-reset': `${now / 1000 + 120}` }), now)).toBe(120_000)
    for (const values of [
      {},
      { 'retry-after': '0' },
      { 'retry-after': 'later' },
      { 'x-ratelimit-remaining': '5', 'x-ratelimit-reset': `${now / 1000 + 120}` },
      { 'x-ratelimit-remaining': '0', 'x-ratelimit-reset': `${now / 1000 - 1}` },
    ]) {
      expect(requestedDelay(headers(values), now)).toBeUndefined()
    }
  })

  test('verify lit l’origine, et dit quand le CDN est en retard', async () => {
    const behind = github({ [at.origin]: { status: 200, text: fresh }, [at.cache]: { status: 200, text: old } })
    const read = await readPublished(CHANNELS.latest, behind.get)
    expect(read.text).toBe(fresh)
    expect(read.confirmed).toBe(true)
    expect(read.lines.join('\n')).toContain('le CDN (raw.githubusercontent.com) sert encore une autre copie')
    expect(behind.asked.map(ask => ask.url)).toEqual([at.origin, at.cache])
    expect(behind.asked[0]!.headers).toEqual(ORIGIN_HEADERS)
    expect(behind.asked[1]!.headers).toEqual({})
    const level = await readPublished(CHANNELS.latest, github({ [at.origin]: { status: 200, text: fresh }, [at.cache]: { status: 200, text: fresh } }).get)
    expect(level.lines).toHaveLength(1)
    const notYet = await readPublished(CHANNELS.latest, github({ [at.origin]: { status: 200, text: fresh } }).get)
    expect(notYet.lines.join('\n')).toContain('le CDN ne le sert pas encore')
    const cdnDown = await readPublished(CHANNELS.latest, github({ [at.origin]: { status: 200, text: fresh }, [at.cache]: new Error('ECONNRESET') }).get)
    expect(cdnDown.text).toBe(fresh)
    expect(cdnDown.lines.join('\n')).toContain('CDN sans réponse (ECONNRESET)')
  })

  test('verify distingue un vrai 404, une copie non confirmée et une double panne', async () => {
    const removed = await readPublished(CHANNELS.latest, github({ [at.cache]: { status: 200, text: old } }).get)
    expect(removed).toEqual({ confirmed: true, lines: [`${CHANNELS.latest} : le CDN sert encore une copie que main n'a plus`] })
    const limited = await readPublished(CHANNELS.latest, github({ [at.origin]: { status: 429, delayMs: 120_000 }, [at.cache]: { status: 200, text: old } }).get)
    expect(limited.text).toBe(old)
    expect(limited.confirmed).toBe(false)
    expect(limited.lines[0]).toStartWith(`ATTENTION ${CHANNELS.latest} : l'origine n'a pas confirmé (HTTP 429, attendre 120 s)`)
    expect(limited.lines[0]).toContain('5 min')
    const silent = await readPublished(CHANNELS.latest, github({ [at.origin]: new Error('timeout') }).get)
    expect(silent.text).toBeUndefined()
    expect(silent.confirmed).toBe(false)
    expect(silent.lines[0]).toContain('sans réponse (timeout)')
    const down = readPublished(CHANNELS.latest, github({ [at.origin]: { status: 500 }, [at.cache]: { status: 503 } }).get)
    await expect(down).rejects.toThrow(`${CHANNELS.latest} : origine HTTP 500 ; CDN HTTP 503`)
  })

  test('ne lit pas un catalogue trop grand même sans Content-Length', async () => {
    let chunks = 0
    const response = new Response(new ReadableStream({
      pull(controller) {
        if (chunks++ === 12) controller.close()
        else controller.enqueue(new Uint8Array(CATALOG_LIMIT / 2))
      },
    }))
    await expect(catalogBody(response)).rejects.toThrow('octets')
    expect(chunks).toBeLessThan(12)
    expect(await catalogBody(new Response(fresh))).toBe(fresh)
  })

  test('partage la limite de l’API entre canaux et borne aussi la dernière lecture', async () => {
    const time = clock()
    const requests: string[] = []
    const get = withCatalogBackoff(async url => {
      requests.push(url)
      return url.startsWith("https://api.github.com/") ? { status: 429, delayMs: 120_000 } : { status: 200, text: old }
    }, time)
    await readPublished(CHANNELS.latest, get)
    await readPublished(CHANNELS.stable, get)
    const other = catalogAddresses(CHANNELS.stable)
    expect(requests).toEqual([at.origin, at.cache, other.cache])
    await time.sleep(120_000)
    await readPublished(CHANNELS.stable, get)
    expect(requests.at(-2)).toBe(other.origin)
    const budget: number[] = []
    await awaitServed(CHANNELS.latest, fresh, async (_url, _headers, left) => {
      budget.push(left ?? -1)
      return { status: 404 }
    }, time, 4_000)
    expect(budget).toEqual([4_000, 1_000])
  })

  test('publish et promote attendent l’origine, bornés, sans passer outre un délai demandé', async () => {
    // Servi à la deuxième lecture.
    const second = clock()
    const soon = github({ [at.origin]: [{ status: 200, text: old }, { status: 200, text: fresh }] })
    expect(await awaitServed(CHANNELS.latest, fresh, soon.get, second)).toEqual({ state: 'same', waitedMs: 3_000 })
    expect(second.slept).toEqual([3_000])
    expect(soon.asked.every(ask => ask.url === at.origin && ask.headers === ORIGIN_HEADERS)).toBe(true)
    // Retry-After respecté avant la lecture suivante.
    const polite = clock()
    const limited = github({ [at.origin]: [{ status: 429, delayMs: 20_000 }, { status: 200, text: fresh }] })
    expect((await awaitServed(CHANNELS.latest, fresh, limited.get, polite)).state).toBe('same')
    expect(polite.slept).toEqual([20_000])
    // Un délai au-delà de ce qui reste : aucune autre demande.
    const blocked = clock()
    const exhausted = github({ [at.origin]: [{ status: 403, delayMs: 3_600_000 }] })
    const refused = await awaitServed(CHANNELS.latest, fresh, exhausted.get, blocked)
    expect(refused).toEqual({ state: 'unknown', waitedMs: 0, reason: 'HTTP 403, attendre 3600 s' })
    expect(exhausted.asked).toHaveLength(1)
    expect(blocked.slept).toEqual([])
    // Toujours l'ancien : arrêt à la limite, jamais au-delà.
    const patient = clock()
    const stale = github({ [at.origin]: { status: 200, text: old } })
    const late = await awaitServed(CHANNELS.latest, fresh, stale.get, patient, 60_000, 3_000)
    expect(late).toEqual({ state: 'stale', waitedMs: 60_000, reason: undefined })
    expect(patient.slept.reduce((sum, ms) => sum + ms, 0)).toBe(60_000)
    expect(stale.asked).toHaveLength(21)
    // Absent (404) ou sans réponse.
    expect((await awaitServed(CHANNELS.latest, fresh, github({}).get, clock(), 0)).state).toBe('absent')
    const lost = await awaitServed(CHANNELS.latest, fresh, github({ [at.origin]: new Error('ENOTFOUND') }).get, clock(), 0)
    expect(lost).toEqual({ state: 'unknown', waitedMs: 0, reason: 'sans réponse (ENOTFOUND)' })
    // Ce que publish et promote disent.
    expect(servedSentence(CHANNELS.latest, { state: 'same', waitedMs: 3_000 })).toContain('« Rechercher une mise à jour » le propose')
    for (const served of [late, refused, { state: 'absent', waitedMs: 0 }]) {
      const said = servedSentence(CHANNELS.latest, served)
      expect(said).toStartWith(`ATTENTION ${CHANNELS.latest}`)
      expect(said).toContain('relancer bun scripts-release.ts verify')
    }
    expect(servedSentence(CHANNELS.latest, refused)).toContain('HTTP 403, attendre 3600 s')
  })
})

describe('passerelle et image disque', () => {
  test('la passerelle conserve les octets et refuse les conflits à la reprise', () => {
    const [native, legacy] = destinations(true)
    expect(destinations(false)).toEqual([native!])
    const item = entry('0.2.0')
    expect(item.url).toStartWith('https://inser-releases.pulseview.app/')
    const other = forDestination(item, legacy!)
    expect(other).toEqual({ ...item, url: `https://github.com/makescape/inser-releases/releases/download/v0.2.0/${archiveName(MAC)}` })
    expect(catalogAddresses('a')).toEqual({
      origin: 'https://api.github.com/repos/makescape/inser-releases/contents/a?ref=main',
      cache: 'https://raw.githubusercontent.com/makescape/inser-releases/main/a',
    })
    expect(() => checkEntry(other)).toThrow('adresse')
    expect(missingEntries([other], [other], 'latest')).toEqual([])
    expect(missingEntries([], [other], 'latest')).toEqual([other])
    for (const change of [{ size: 2 }, { sha256: 'b'.repeat(64) }, { build: '0.2.0+1234567' }, { url: item.url }]) {
      expect(() => missingEntries([{ ...other, ...change }], [other], 'latest')).toThrow('une autre')
    }
  })

  test('la page lie le dmg du tag, sa taille et son empreinte sans changer le catalogue', () => {
    const item = entry('0.2.0')
    const dmg = { size: 14, sha256: 'b'.repeat(64) }
    const body = releaseBody(item, 'guide', dmg)
    const name = dmgName(MAC)
    expect(name).toBe('inser.dmg')
    expect(body).toContain(`${RELEASES}v0.2.0/${name}`)
    expect(dmgFromPage(item, body)).toEqual(dmg)
    for (const bad of [body + body, body.replace(dmg.sha256, 'zz'), body.replaceAll('v0.2.0/', 'v0.3.0/'), '']) {
      expect(() => dmgFromPage(item, bad)).toThrow('dmg')
    }
  })
})
