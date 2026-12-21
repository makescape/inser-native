// Tests de packaging/install.sh (DEV-INS-2), entièrement hors ligne et sans secret.
//
// - Le vérificateur JavaScript embarqué (SHA-512, Ed25519, format du catalogue) est extrait tel
//   quel du script et éprouvé contre node:crypto et des catalogues signés par une clé jetable.
// - La source distribuée est contrôlée sans être exécutée : épingles identiques à l'app, aucune
//   variable d'environnement ni chemin de test qui les remplace.
// - Les scénarios de bout en bout lancent une COPIE DÉRIVÉE dans un dossier temporaire neuf : seul
//   le bloc « épingles » (outils, /Applications) et la ligne des clés y sont remplacés par des
//   doubles locaux (curl, osascript, codesign, spctl, ps, open, uname, sysctl, id). Le vrai réseau,
//   la vraie signature, Gatekeeper, le trousseau, /Applications et ~/Applications ne sont jamais
//   touchés. tar, gzip, openssl, ditto, PlistBuddy et find du système travaillent sur des
//   fichiers synthétiques du dossier temporaire.
import { afterEach, describe, expect, test } from 'bun:test'
import {
  createHash,
  createPrivateKey,
  createPublicKey,
  generateKeyPairSync,
  sign as edSign,
  type KeyObject,
} from 'node:crypto'
import {
  chmodSync,
  existsSync,
  lstatSync,
  mkdirSync,
  mkdtempSync,
  readFileSync,
  readdirSync,
  readlinkSync,
  realpathSync,
  rmSync,
  writeFileSync,
} from 'node:fs'
import { tmpdir } from 'node:os'
import { join } from 'node:path'

const HERE = import.meta.dir
const SCRIPT_PATH = join(HERE, 'install.sh')
const SCRIPT = readFileSync(SCRIPT_PATH, 'utf8')
const REPO = join(HERE, '..')
const CATALOG_RS = readFileSync(join(REPO, 'crates/inser-core/src/catalog.rs'), 'utf8')
const APP_UPDATE_RS = readFileSync(join(REPO, 'crates/inser-core/src/app_update/mod.rs'), 'utf8')
const PACKAGER = readFileSync(join(REPO, 'packaging/Packager.toml'), 'utf8')

const RELEASES = 'https://inser-releases.pulseview.app/'
const TARGET = 'aarch64-apple-darwin'
const TEAM = 'TEAMAAAAAA'
const PINNED_BLOCK = /# >>> épingles\n[\s\S]*?# <<< épingles\n/
const KEYS_LINE = /^var PUBLIC_KEYS = \[[^\]]*\];$/m

const sha256 = (bytes: Uint8Array | string) => createHash('sha256').update(bytes).digest('hex')

// --- Le vérificateur embarqué ------------------------------------------------------------------

function verifierSource(script = SCRIPT): string {
  const found = /<<'INSER_VERIFIER'\n([\s\S]*?)\nINSER_VERIFIER\n/.exec(script)
  if (!found) throw new Error('vérificateur introuvable dans install.sh')
  return found[1]!
}

type Verifier = {
  run: (argv: string[]) => string
  sha512: (bytes: Uint8Array) => Uint8Array
  ed25519Verify: (key: Uint8Array, message: Uint8Array, signature: Uint8Array) => boolean
  recoverX: (y: bigint, sign: number) => bigint | null
  leInt: (bytes: Uint8Array) => bigint
}

function loadVerifier(keys?: string[]): Verifier {
  let source = verifierSource()
  if (keys) source = source.replace(KEYS_LINE, `var PUBLIC_KEYS = [${keys.map(k => `'${k}'`).join(', ')}];`)
  return new Function(`${source}\nreturn { run: run, sha512: sha512, ed25519Verify: ed25519Verify, recoverX: recoverX, leInt: leInt };`)() as Verifier
}

type Pair = { privateKey: KeyObject; publicHex: string }

function keyPair(): Pair {
  const { privateKey, publicKey } = generateKeyPairSync('ed25519')
  return { privateKey, publicHex: Buffer.from(publicKey.export({ format: 'der', type: 'spki' })).subarray(-32).toString('hex') }
}

function envelopeOf(catalog: string, pair: Pair, signature?: string): string {
  return JSON.stringify({ catalog, signature: signature ?? Buffer.from(edSign(null, Buffer.from(catalog, 'utf8'), pair.privateKey)).toString('hex') })
}

type Release = { version: string; build: string; target?: string; size: number | string; sha256: string; url?: string; notes?: unknown; publishedAt?: unknown }

function catalogText(releases: Release[], extra: Record<string, unknown> = {}): string {
  return JSON.stringify({
    schema: 1,
    product: 'inser',
    releases: releases.map(r => ({ target: TARGET, url: `${RELEASES}v${r.version}/inser-${TARGET}.tar.gz`, notes: ['Notes'], publishedAt: '2026-12-16T10:00:00Z', ...r })),
    ...extra,
  })
}

const hexOf = (text: string | Uint8Array) => Buffer.from(text as string).toString('hex')

function entry(version: string, rest: Partial<Release> = {}): Release {
  return { version, build: `${version}+abc1234`, size: 1000, sha256: 'ab'.repeat(32), ...rest }
}

describe('vérificateur embarqué : SHA-512 et Ed25519', () => {
  const verifier = loadVerifier()

  test('SHA-512 identique à node:crypto, de 0 à 300 octets, aux bords de bloc et sur 200 Kio', () => {
    const lengths = [...Array(301).keys(), 111, 112, 127, 128, 129, 239, 240, 255, 256, 257, 200 * 1024 + 3]
    for (const length of lengths) {
      const bytes = new Uint8Array(length)
      for (let i = 0; i < length; i++) bytes[i] = (i * 131 + length * 7) & 255
      const expected = createHash('sha512').update(bytes).digest('hex')
      expect(Buffer.from(verifier.sha512(bytes)).toString('hex')).toBe(expected)
    }
  })

  test('RFC 8032, test 1 : clé dérivée par node, signature acceptée', () => {
    const seed = Buffer.from('9d61b19deffd5a60ba844af492ec2cc44449c5697b326919703bac031cae7f60', 'hex')
    const privateKey = createPrivateKey({ key: Buffer.concat([Buffer.from('302e020100300506032b657004220420', 'hex'), seed]), format: 'der', type: 'pkcs8' })
    const publicKey = Buffer.from(createPublicKey(privateKey).export({ format: 'der', type: 'spki' })).subarray(-32)
    expect(publicKey.toString('hex')).toBe('d75a980182b10ab7d54bfed3c964073a0ee172f3daa62325af021a68f707511a')
    const signature = Buffer.from(edSign(null, Buffer.alloc(0), privateKey))
    expect(signature.toString('hex')).toBe('e5564300c360ac729086e2cc806e828a84877f1eb8e5d974d873e065224901555fb8821590a33bacc61e39701cf9b46bd25bf5f0595bbe24655141438e7a100b')
    expect(verifier.ed25519Verify(publicKey, new Uint8Array(0), signature)).toBe(true)
  })

  test('signatures de node acceptées ; message, signature, clé altérés ou s + L refusés', () => {
    const L = (1n << 252n) + 27742317777372353535851937790883648493n
    for (let round = 0; round < 24; round++) {
      const pair = keyPair()
      const key = Buffer.from(pair.publicHex, 'hex')
      const message = Buffer.from(`catalogue ${round} ${'é'.repeat(round)}`)
      const signature = Buffer.from(edSign(null, message, pair.privateKey))
      expect(verifier.ed25519Verify(key, message, signature)).toBe(true)
      const otherMessage = Buffer.from(message)
      otherMessage[round % otherMessage.length]! ^= 1
      expect(verifier.ed25519Verify(key, otherMessage, signature)).toBe(false)
      const otherSignature = Buffer.from(signature)
      otherSignature[round % 64]! ^= 0x10
      expect(verifier.ed25519Verify(key, message, otherSignature)).toBe(false)
      expect(verifier.ed25519Verify(Buffer.from(keyPair().publicHex, 'hex'), message, signature)).toBe(false)
      // Malléabilité : s + L décrit le même point mais n'est pas canonique.
      let s = verifier.leInt(signature.subarray(32)) + L
      const malleable = Buffer.from(signature)
      for (let i = 32; i < 64; i++) { malleable[i] = Number(s & 255n); s >>= 8n }
      expect(verifier.ed25519Verify(key, message, malleable)).toBe(false)
    }
  })

  test('les deux clés publiques épinglées sont des points valides', () => {
    for (const hex of pinnedKeys()) {
      const raw = Buffer.from(hex, 'hex')
      const sign = raw[31]! >> 7
      raw[31]! &= 127
      expect(verifier.recoverX(verifier.leInt(raw), sign)).not.toBeNull()
    }
  })
})

describe('vérificateur embarqué : le catalogue au format de l’app', () => {
  const pair = keyPair()
  const verifier = loadVerifier([pair.publicHex])
  const run = (envelope: string | Uint8Array) => verifier.run([hexOf(envelope)])
  const signedRun = (catalog: string) => run(envelopeOf(catalog, pair))

  test('rend la plus récente version valide pour la cible, quel que soit l’ordre', () => {
    const catalog = catalogText([
      entry('0.1.3'),
      entry('0.2.0', { target: 'x86_64-pc-windows-msvc' }),
      entry('0.1.10', { sha256: 'CD'.repeat(32), size: 4242 }),
      entry('0.1.9'),
    ])
    expect(signedRun(catalog)).toBe([
      'ok',
      'version=0.1.10',
      'build=0.1.10+abc1234',
      'size=4242',
      `sha256=${'cd'.repeat(32)}`,
      `url=${RELEASES}v0.1.10/inser-${TARGET}.tar.gz`,
    ].join('\n'))
  })

  test('canal vide : aucune entrée pour la cible', () => {
    expect(signedRun(catalogText([]))).toBe('empty')
    expect(signedRun(catalogText([entry('0.1.4', { target: 'x86_64-apple-darwin' })]))).toBe('empty')
  })

  test('entrées de la cible toutes invalides : erreur, pas canal vide (comme l’app)', () => {
    for (const bad of [
      entry('0.1.4', { build: '0.1.4+xyz' }),
      entry('0.1.4', { build: '0.1.5+abc1234' }),
      entry('0.1.4', { size: 0 }),
      entry('0.1.4', { size: 512 * 1024 * 1024 + 1 }),
      entry('0.1.4', { sha256: 'ab'.repeat(31) }),
      entry('0.1.4', { url: `https://github.com/makescape/inser-releases/releases/download/v0.1.4/inser-${TARGET}.tar.gz` }),
      entry('0.1.4', { url: 'https://example.com/inser.tar.gz' }),
      entry('1.2', { build: '1.2+abc1234' }),
    ]) expect(signedRun(catalogText([bad]))).toBe('refused\ninvalid-entries')
  })

  test('une entrée invalide est écartée, la suivante valide est prise', () => {
    const verdict = signedRun(catalogText([entry('0.3.0', { sha256: 'zz' }), entry('0.2.0')]))
    expect(verdict.split('\n')[1]).toBe('version=0.2.0')
  })

  test('entrée douteuse : version à zéro de tête, adresse inattendue, build en majuscules', () => {
    expect(signedRun(catalogText([entry('01.2.3', { build: '01.2.3+abc1234', url: `${RELEASES}v01.2.3/inser-${TARGET}.tar.gz` })]))).toBe('refused\ndoubtful')
    for (const url of [`${RELEASES}v0.1.4/autre.tar.gz`, archiveUrl('0.1.5'), archiveUrl('0.1.4') + '?x', archiveUrl('0.1.4') + '#x']) {
      expect(signedRun(catalogText([entry('0.1.4', { url })]))).toBe('refused\ndoubtful')
    }
    expect(signedRun(catalogText([entry('0.1.4', { build: '0.1.4+ABC1234' })]))).toBe('refused\ndoubtful')
  })

  test('signature invalide, d’une autre clé, catalogue modifié après signature : refus', () => {
    const catalog = catalogText([entry('0.1.4')])
    expect(run(envelopeOf(catalog, keyPair()))).toBe('refused\nsignature')
    expect(run(envelopeOf(catalog, pair, '00'.repeat(64)))).toBe('refused\nsignature')
    expect(run(envelopeOf(catalog, pair, 'zz'.repeat(64)))).toBe('refused\nsignature')
    expect(run(envelopeOf(catalog, pair, 'ab'.repeat(63)))).toBe('refused\nsignature')
    const signed = JSON.parse(envelopeOf(catalog, pair))
    signed.catalog = signed.catalog.replace('0.1.4', '0.1.5')
    expect(run(JSON.stringify(signed))).toBe('refused\nsignature')
  })

  test('signature en majuscules acceptée (hex de l’app)', () => {
    const catalog = catalogText([entry('0.1.4')])
    const signed = JSON.parse(envelopeOf(catalog, pair))
    expect(run(JSON.stringify({ ...signed, signature: signed.signature.toUpperCase() })).split('\n')[0]).toBe('ok')
  })

  test('la source distribuée refuse un catalogue signé par une clé jetable', () => {
    expect(loadVerifier().run([hexOf(envelopeOf(catalogText([entry('0.1.4')]), pair))])).toBe('refused\nsignature')
  })

  test('enveloppe illisible : UTF-8 invalide, BOM, clé en double, texte après, champ manquant, trop grande', () => {
    const catalog = catalogText([entry('0.1.4')])
    const good = envelopeOf(catalog, pair)
    const signature = JSON.parse(good).signature
    expect(run(Buffer.concat([Buffer.from([0xef, 0xbb, 0xbf]), Buffer.from(good)]))).toBe('refused\nenvelope')
    expect(run(Buffer.concat([Buffer.from(good.slice(0, -1)), Buffer.from([0xc3, 0x28]), Buffer.from('}')]))).toBe('refused\nenvelope')
    expect(run(`{"catalog":${JSON.stringify(catalog)},"catalog":${JSON.stringify(catalog)},"signature":"${signature}"}`)).toBe('refused\nenvelope')
    expect(run(`${good} x`)).toBe('refused\nenvelope')
    expect(run(JSON.stringify({ catalog }))).toBe('refused\nenvelope')
    expect(run('[]')).toBe('refused\nenvelope')
    expect(run(JSON.stringify({ catalog: 1, signature }))).toBe('refused\nenvelope')
    expect(run(`{"catalog":"\\ud800","signature":"${signature}"}`)).toBe('refused\nenvelope')
    expect(run(`${good}${' '.repeat(262144)}`)).toBe('refused\nenvelope')
    expect(verifier.run([])).toBe('refused\nusage')
    expect(verifier.run(['abc'])).toBe('refused\nenvelope')
  })

  test('catalogue signé mais hors format : schéma, produit, types, nombres non entiers', () => {
    const r = (version: string) => ({ version, build: `${version}+abc1234`, target: TARGET, size: 1000, sha256: 'ab'.repeat(32), url: `${RELEASES}v${version}/inser-${TARGET}.tar.gz` })
    const cases = [
      JSON.stringify({ schema: 2, product: 'inser', releases: [r('0.1.4')] }),
      JSON.stringify({ schema: 1, product: 'termorcharness', releases: [r('0.1.4')] }),
      JSON.stringify({ schema: 1, product: 'inser' }),
      JSON.stringify({ schema: '1', product: 'inser', releases: [] }),
      JSON.stringify({ schema: 1, product: 'inser', releases: [{ ...r('0.1.4'), size: '1000' }] }),
      JSON.stringify({ schema: 1, product: 'inser', releases: [{ ...r('0.1.4'), notes: null }] }),
      JSON.stringify({ schema: 1, product: 'inser', releases: [{ ...r('0.1.4'), notes: [1] }] }),
      JSON.stringify({ schema: 1, product: 'inser', releases: [{ ...r('0.1.4'), publishedAt: 3 }] }),
      JSON.stringify({ schema: 1, product: 'inser', releases: [r('0.1.4'), 'x'] }),
      JSON.stringify({ schema: 1, product: 'inser', releases: [{ ...r('0.1.4'), target: undefined }] }),
      JSON.stringify({ schema: 1, product: 'inser', releases: [r('0.1.4')] }).replace('"size":1000', '"size":1000.0'),
      JSON.stringify({ schema: 1, product: 'inser', releases: [r('0.1.4')] }).replace('"size":1000', '"size":1e3'),
      JSON.stringify({ schema: 1, product: 'inser', releases: [r('0.1.4')] }).replace('"size":1000', '"size":-1'),
      JSON.stringify({ schema: 1, product: 'inser', releases: [r('0.1.4')] }).replace('"size":1000', '"size":18446744073709551616'),
      JSON.stringify({ schema: 1, product: 'inser', releases: [r('0.1.4')] }).replace('"schema":1', '"schema":4294967297'),
      `{"schema":1,"schema":1,"product":"inser","releases":[]}`,
      '"inser"',
    ]
    for (const catalog of cases) expect(signedRun(catalog)).toBe('refused\nformat')
  })

  test('champs facultatifs comme l’app : notes absentes, publishedAt null, champs inconnus ignorés', () => {
    const catalog = JSON.stringify({
      schema: 1,
      product: 'inser',
      extra: { any: [1, 2, { x: null }] },
      releases: [{ version: '0.1.4', build: '0.1.4+abc1234', target: TARGET, size: 1000, sha256: 'ab'.repeat(32), url: `${RELEASES}v0.1.4/inser-${TARGET}.tar.gz`, publishedAt: null, more: true }],
    })
    expect(signedRun(catalog).split('\n')[0]).toBe('ok')
  })
})

// --- La source distribuée -----------------------------------------------------------------------

function pinnedKeys(): string[] {
  const block = /pub\(crate\) const PUBLIC_KEYS: &\[&str\] = &\[([\s\S]*?)\];/.exec(CATALOG_RS)
  if (!block) throw new Error('PUBLIC_KEYS introuvable dans catalog.rs')
  return [...block[1]!.matchAll(/"([0-9a-f]{64})"/g)].map(m => m[1]!)
}

describe('source distribuée (lue, jamais exécutée)', () => {
  test('les clés du vérificateur sont exactement celles de l’app (catalog.rs)', () => {
    const keys = pinnedKeys()
    expect(keys.length).toBe(2)
    expect(KEYS_LINE.exec(verifierSource())![0]).toBe(`var PUBLIC_KEYS = [${keys.map(k => `'${k}'`).join(', ')}];`)
  })

  test('les constantes reprennent celles de l’app : dépôt, adresses, produit, cible, limite, identifiant', () => {
    expect(APP_UPDATE_RS).toContain(`const RELEASES: &str = "${RELEASES}";`)
    expect(APP_UPDATE_RS).toContain('const ARCHIVE_LIMIT: u64 = 512 * 1024 * 1024;')
    expect(APP_UPDATE_RS).toContain('Channel::Stable => "inser-catalog.json"')
    expect(APP_UPDATE_RS).toContain('Channel::Latest => "inser-catalog-latest.json"')
    expect(PACKAGER).toContain('product-name = "Inser"')
    expect(PACKAGER).toContain('identifier = "dev.inser.app"')
    const source = verifierSource()
    expect(source).toContain(`var RELEASES = '${RELEASES}';`)
    expect(source).toContain(`var TARGET = '${TARGET}';`)
    expect(source).toContain("var PRODUCT = 'inser';")
    expect(source).toContain('var ARCHIVE_LIMIT = 536870912n;')
    expect(SCRIPT).toContain(`RELEASES='${RELEASES}'`)
    expect(SCRIPT).toContain(`TARGET='${TARGET}'`)
    expect(SCRIPT).toContain('ARCHIVE_LIMIT=536870912\n')
    expect(SCRIPT).toContain("BUNDLE_ID='dev.inser.app'")
  })

  test('le bloc des épingles est celui attendu : outils du système par chemin absolu, /Applications', () => {
    const blocks = SCRIPT.match(new RegExp(PINNED_BLOCK.source, 'g')) ?? []
    expect(blocks.length).toBe(1)
    expect(blocks[0]).toBe([
      '# >>> épingles',
      "SYSTEM_APPS='/Applications'",
      "CURL='/usr/bin/curl'",
      "OSASCRIPT='/usr/bin/osascript'",
      "CODESIGN='/usr/bin/codesign'",
      "SPCTL='/usr/sbin/spctl'",
      "OPEN='/usr/bin/open'",
      "PS='/bin/ps'",
      "UNAME='/usr/bin/uname'",
      "SYSCTL='/usr/sbin/sysctl'",
      "ID='/usr/bin/id'",
      '# <<< épingles',
      '',
    ].join('\n'))
  })

  test('aucune variable d’environnement, aucun chemin de test ne remplace une épingle', () => {
    const shell = SCRIPT.replace(verifierSource(), '')
    // Les seules valeurs reprises de l'environnement : langue, HOME, TMPDIR (jamais une épingle).
    const expansions = [...shell.matchAll(/\$\{([A-Z_][A-Z0-9_]*):[-=?+]/g)].map(m => m[1]!)
    expect([...new Set(expansions)].sort()).toEqual(['HOME', 'LANG', 'LC_ALL', 'LC_MESSAGES', 'TMPDIR'])
    expect(shell).not.toMatch(/\$\{?INSER_/)
    expect(shell).not.toMatch(/fixture|mock|\/tmp\/inser-install-test/i)
    for (const name of ['SYSTEM_APPS', 'CURL', 'OSASCRIPT', 'CODESIGN', 'SPCTL', 'OPEN', 'PS', 'UNAME', 'SYSCTL', 'ID', 'PLISTBUDDY', 'BUNDLE_ID', 'RELEASES', 'TARGET']) {
      expect(shell.match(new RegExp(`^\\s*${name}=`, 'gm'))?.length).toBe(1)
    }
    expect(shell).toContain("PATH='/usr/bin:/bin:/usr/sbin:/sbin'")
  })

  test('rien ne s’exécute avant la dernière ligne (téléchargement partiel par curl | sh)', () => {
    const lines = SCRIPT.trimEnd().split('\n')
    expect(lines.at(-1)).toBe('main "$@"')
    expect(SCRIPT.match(/^main "\$@"$/gm)?.length).toBe(1)
  })

  test('chaque curl est en HTTPS seul, sans ~/.curlrc ; aucun contournement ni surcroît de droits', () => {
    const shell = SCRIPT.replace(verifierSource(), '')
    const calls = shell.match(/"\$CURL"[^\n]*/g) ?? []
    expect(calls.length).toBe(2)
    for (const call of calls) expect(call).toContain('"$CURL" -q --proto =https --proto-redir =https --tlsv1.2')
    // Hors messages : aucune commande sudo, xattr, chmod… (le mot « sudo » n'apparaît que dans un refus).
    const commands = shell.split('\n').filter(line => !/^\s*(#|fail |say |warn |"[^"]*" *\\?$)/.test(line)).map(line => line.replace(/"[^"]*"/g, '""'))
    expect(commands.join('\n')).not.toMatch(/\bsudo\b/)
    for (const forbidden of [/\bxattr\b/, /quarantine/, /--master-disable/, /spctl --add/, /--insecure/, / -k /, /\bchmod\b/, /\bchown\b/, /\bsecurity\b/, /\bkillall\b/, /\bpkill\b/, /launchctl/, /lsregister/]) {
      expect(shell).not.toMatch(forbidden)
    }
  })
})

// --- Archives synthétiques ----------------------------------------------------------------------

type TarEntry = { name: string; type?: '0' | '1' | '2' | '5'; mode?: number; data?: string | Uint8Array; link?: string }

function tarGz(entries: TarEntry[]): Buffer {
  const blocks: Buffer[] = []
  for (const e of entries) {
    const type = e.type ?? (e.name.endsWith('/') ? '5' : '0')
    const data = type === '0' ? Buffer.from(e.data ?? '') : Buffer.alloc(0)
    const header = Buffer.alloc(512)
    header.write(e.name, 0, 100, 'utf8')
    header.write(`${(e.mode ?? (type === '5' ? 0o755 : 0o644)).toString(8).padStart(7, '0')}\0`, 100)
    header.write('0000000\0', 108)
    header.write('0000000\0', 116)
    header.write(`${data.length.toString(8).padStart(11, '0')}\0`, 124)
    header.write(`${Math.floor(Date.UTC(2026, 11, 16) / 1000).toString(8).padStart(11, '0')}\0`, 136)
    header.write('        ', 148)
    header.write(type, 156)
    if (e.link) header.write(e.link, 157, 100, 'utf8')
    header.write('ustar\0', 257)
    header.write('00', 263)
    let sum = 0
    for (const byte of header) sum += byte
    header.write(`${sum.toString(8).padStart(6, '0')}\0 `, 148)
    blocks.push(header, data, Buffer.alloc((512 - (data.length % 512)) % 512))
  }
  blocks.push(Buffer.alloc(1024))
  return Buffer.from(Bun.gzipSync(Buffer.concat(blocks)))
}

function plist(id: string, version: string, executable = 'inser'): string {
  return `<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
<key>CFBundleIdentifier</key><string>${id}</string>
<key>CFBundleShortVersionString</key><string>${version}</string>
<key>CFBundleExecutable</key><string>${executable}</string>
</dict></plist>
`
}

type BundleSpec = { version: string; build?: string; id?: string; signature?: string; binary?: string; exeMode?: number; extra?: TarEntry[] }

function bundleEntries(spec: BundleSpec): TarEntry[] {
  const build = spec.build ?? `${spec.version}+abc1234`
  return [
    { name: 'inser.app/' },
    { name: 'inser.app/Contents/' },
    { name: 'inser.app/Contents/MacOS/' },
    { name: 'inser.app/Contents/Resources/' },
    { name: 'inser.app/Contents/_CodeSignature/' },
    { name: 'inser.app/Contents/Info.plist', data: plist(spec.id ?? 'dev.inser.app', spec.version) },
    { name: 'inser.app/Contents/MacOS/inser', mode: spec.exeMode ?? 0o755, data: spec.binary ?? `#!/bin/sh\n# inser ${build}\nexit 0\n` },
    { name: 'inser.app/Contents/Resources/test-signature', data: `${spec.signature ?? `developer-id ${TEAM} notarized`}\n` },
    { name: 'inser.app/Contents/_CodeSignature/CodeResources', data: '<plist/>\n' },
    ...(spec.extra ?? []),
  ]
}

/** Une app déjà installée, dont le nom peut différer de la racine de l'archive. */
function writeBundle(app: string, spec: BundleSpec) {
  for (const e of bundleEntries(spec)) {
    const path = join(app, e.name.slice('inser.app/'.length))
    if (e.name.endsWith('/')) mkdirSync(path, { recursive: true })
    else writeFileSync(path, e.data ?? '', { mode: e.mode ?? 0o644 })
  }
}

// --- Le labo : copie dérivée et doubles ---------------------------------------------------------

type Lab = {
  root: string
  bin: string
  net: string
  state: string
  apps: string
  home: string
  tmp: string
  script: string
  pair: Pair
}

const labs: Lab[] = []

afterEach(() => {
  for (const lab of labs.splice(0)) {
    for (const dir of [lab.apps, join(lab.home, 'Applications')]) if (existsSync(dir)) chmodSync(dir, 0o755)
    rmSync(lab.root, { recursive: true, force: true })
  }
})

const q = (path: string) => {
  if (path.includes("'")) throw new Error(`chemin inattendu : ${path}`)
  return `'${path}'`
}

function tsDouble(lab: Lab, name: string, body: string) {
  const file = join(lab.bin, `${name}.ts`)
  writeFileSync(file, `const LAB = ${JSON.stringify(lab.root)}, STATE = ${JSON.stringify(lab.state)}, NET = ${JSON.stringify(lab.net)};\n${body}`)
  shDouble(lab, name, `exec ${q(process.execPath)} ${q(file)} "$@"`)
}

function shDouble(lab: Lab, name: string, body: string) {
  writeFileSync(join(lab.bin, name), `#!/bin/sh\n${body}\n`, { mode: 0o755 })
}

// Une installation concurrente qui se termine pendant le téléchargement de l'archive : si
// STATE/on-archive.json ({ from, to }) existe, le bundle « from » remplace « to » juste avant que
// l'archive soit servie (une seule fois).
const CURL_DOUBLE = `
import { appendFileSync, existsSync, readFileSync, renameSync, rmSync, writeFileSync } from 'node:fs'
const args = process.argv.slice(2)
appendFileSync(STATE + '/curl.log', JSON.stringify(args) + '\\n')
const at = (flag: string) => { const i = args.indexOf(flag); return i >= 0 ? args[i + 1] : undefined }
if (args[0] !== '-q' || at('--proto') !== '=https' || at('--proto-redir') !== '=https' || !args.includes('--tlsv1.2')) {
  process.stderr.write('double curl : options de sécurité absentes\\n'); process.exit(98)
}
const url = args.find(a => a.startsWith('https://'))
if (!url) process.exit(97)
const key = NET + '/' + encodeURIComponent(url)
const code = existsSync(key + '.code') ? readFileSync(key + '.code', 'utf8').trim() : existsSync(key) ? '200' : '404'
const out = at('-o'), write = at('-w'), max = at('--max-filesize')
if (code === '000') { process.stderr.write('curl: (6) Could not resolve host\\n'); if (write) process.stdout.write('000'); process.exit(6) }
const body = code === '200' ? readFileSync(key) : Buffer.from('{"message":"Not Found"}')
if (code === '200' && max !== undefined && body.length > Number(max)) { process.stderr.write('curl: (63) Maximum file size exceeded\\n'); if (write) process.stdout.write(code); process.exit(63) }
if (args.includes('-f') && Number(code) >= 400) { process.stderr.write('curl: (22) The requested URL returned error: ' + code + '\\n'); process.exit(22) }
const hook = STATE + '/on-archive.json'
if (url.endsWith('.tar.gz') && existsSync(hook)) {
  const { from, to } = JSON.parse(readFileSync(hook, 'utf8')) as { from: string; to: string }
  rmSync(hook)
  rmSync(to, { recursive: true, force: true })
  renameSync(from, to)
}
if (out) writeFileSync(out, body)
if (write === '%{http_code}') process.stdout.write(code)
`

const OSASCRIPT_DOUBLE = `
import { appendFileSync, readFileSync } from 'node:fs'
const args = process.argv.slice(2)
appendFileSync(STATE + '/osascript.log', JSON.stringify(args.slice(0, 3)) + '\\n')
if (args[0] !== '-l' || args[1] !== 'JavaScript' || args.length !== 4 || !args[2]!.startsWith(LAB)) process.exit(96)
const run = new Function(readFileSync(args[2]!, 'utf8') + '\\nreturn run;')()
process.stdout.write(String(run(args.slice(3))) + '\\n')
`

// Signature simulée lue dans Contents/Resources/test-signature : « developer-id ÉQUIPE notarized
// [no-runtime|no-timestamp|wrong-id] », « adhoc », « broken ». Le labo peut aussi faire échouer
// (fail-verify) ou suspendre (hang-verify) la vérification d'un chemin donné.
const CODESIGN_DOUBLE = `
import { appendFileSync, existsSync, readFileSync, writeFileSync } from 'node:fs'
const args = process.argv.slice(2)
appendFileSync(STATE + '/codesign.log', JSON.stringify(args) + '\\n')
const app = args[args.length - 1]!
if (!app.startsWith(LAB)) process.exit(94)
const read = (path: string) => { try { return readFileSync(path, 'utf8').trim() } catch { return '' } }
const [kind = 'unsigned', team = '', , ...flags] = (read(app + '/Contents/Resources/test-signature') || 'unsigned').split(/\\s+/)
if (args.includes('--verify')) {
  if (read(STATE + '/hang-verify') === app) {
    writeFileSync(STATE + '/verify-reached', '')
    for (let i = 0; i < 600 && !existsSync(STATE + '/release'); i++) Bun.sleepSync(50)
  }
  if (read(STATE + '/fail-verify') === app || kind === 'broken' || kind === 'unsigned') {
    process.stderr.write(app + ': a sealed resource is missing or invalid\\n'); process.exit(1)
  }
  const requirement = args.find(a => a.startsWith('--test-requirement='))
  if (requirement) {
    const text = requirement.slice('--test-requirement='.length)
    const ok = kind === 'developer-id' && !flags.includes('wrong-id') && text.startsWith('=anchor apple generic and identifier "dev.inser.app" and ') &&
      text.includes('certificate 1[field.1.2.840.113635.100.6.2.6] exists') && text.includes('certificate leaf[field.1.2.840.113635.100.6.1.13] exists') &&
      text.endsWith('certificate leaf[subject.OU] = "' + team + '"')
    if (!ok) { process.stderr.write(app + ': test-requirement: code failed to satisfy specified code requirement(s)\\n'); process.exit(3) }
  }
  process.exit(0)
}
if (args[0] === '-dvvv' && args.length === 2) {
  if (kind === 'unsigned') { process.stderr.write(app + ': code object is not signed at all\\n'); process.exit(1) }
  const flagsText = kind === 'adhoc' ? '0x2(adhoc)' : flags.includes('no-runtime') ? '0x0(none)' : '0x10000(runtime)'
  const lines = ['Executable=' + app + '/Contents/MacOS/inser', 'Identifier=' + (flags.includes('wrong-id') ? 'com.example.other' : 'dev.inser.app'),
    'Format=app bundle with Mach-O thin (arm64)', 'CodeDirectory v=20500 size=1234 flags=' + flagsText + ' hashes=30+7 location=embedded']
  if (kind === 'adhoc') lines.push('Signature=adhoc', 'TeamIdentifier=not set')
  else {
    lines.push('Signature size=9000', 'Authority=Developer ID Application: Test Team (' + team + ')', 'Authority=Developer ID Certification Authority', 'Authority=Apple Root CA')
    if (!flags.includes('no-timestamp')) lines.push('Timestamp=16 Dec 2026 at 10:00:00')
    lines.push('TeamIdentifier=' + team)
  }
  process.stderr.write(lines.join('\\n') + '\\n')
  process.exit(0)
}
process.exit(95)
`

const SPCTL_DOUBLE = `
import { appendFileSync, readFileSync } from 'node:fs'
const args = process.argv.slice(2)
appendFileSync(STATE + '/spctl.log', JSON.stringify(args) + '\\n')
const app = args[args.length - 1]!
if (!app.startsWith(LAB) || args.slice(0, 4).join(' ') !== '--assess --type execute -vvvv') process.exit(94)
let marker = ''
try { marker = readFileSync(app + '/Contents/Resources/test-signature', 'utf8').trim() } catch {}
const [kind, team, notarized] = marker.split(/\\s+/)
if (kind === 'developer-id' && notarized === 'notarized') {
  process.stderr.write(app + ': accepted\\nsource=Notarized Developer ID\\norigin=Developer ID Application: Test Team (' + team + ')\\n'); process.exit(0)
}
process.stderr.write(app + ': rejected\\nsource=Unnotarized Developer ID\\n'); process.exit(3)
`

function makeLab(): Lab {
  const root = realpathSync(mkdtempSync(join(tmpdir(), 'inser-install-test-')))
  const lab: Lab = {
    root,
    bin: join(root, 'bin'),
    net: join(root, 'net'),
    state: join(root, 'state'),
    apps: join(root, 'Applications'),
    home: join(root, 'home'),
    tmp: join(root, 'tmp'),
    script: join(root, 'install-derived.sh'),
    pair: keyPair(),
  }
  for (const dir of [lab.bin, lab.net, lab.state, lab.apps, lab.home, lab.tmp]) mkdirSync(dir)
  labs.push(lab)
  tsDouble(lab, 'curl', CURL_DOUBLE)
  tsDouble(lab, 'osascript', OSASCRIPT_DOUBLE)
  tsDouble(lab, 'codesign', CODESIGN_DOUBLE)
  tsDouble(lab, 'spctl', SPCTL_DOUBLE)
  const state = (file: string) => q(join(lab.state, file))
  shDouble(lab, 'ps', `[ -f ${state('ps-fail')} ] && exit 1\nif [ -f ${state('ps.txt')} ]; then cat ${state('ps.txt')}; else printf '%s\\n' /sbin/launchd '/bin/zsh -l'; fi`)
  shDouble(lab, 'open', `printf '%s\\n' "$*" >>${state('open.log')}`)
  shDouble(lab, 'uname', `case $1 in -s) cat ${state('os')} 2>/dev/null || echo Darwin ;; -m) cat ${state('arch')} 2>/dev/null || echo arm64 ;; *) exit 1 ;; esac`)
  shDouble(lab, 'sysctl', `[ "$*" = '-in hw.optional.arm64' ] || exit 1\ncat ${state('arm64')} 2>/dev/null || echo 0`)
  shDouble(lab, 'id', `[ "$1" = -u ] || exit 1\ncat ${state('uid')} 2>/dev/null || echo 501`)
  writeFileSync(lab.script, derive(lab))
  return lab
}

/** La copie dérivée : seuls le bloc des épingles et la ligne des clés diffèrent de la source. */
function derive(lab: Lab): string {
  const tool = (name: string) => q(join(lab.bin, name))
  const block = [
    '# >>> épingles',
    `SYSTEM_APPS=${q(lab.apps)}`,
    `CURL=${tool('curl')}`,
    `OSASCRIPT=${tool('osascript')}`,
    `CODESIGN=${tool('codesign')}`,
    `SPCTL=${tool('spctl')}`,
    `OPEN=${tool('open')}`,
    `PS=${tool('ps')}`,
    `UNAME=${tool('uname')}`,
    `SYSCTL=${tool('sysctl')}`,
    `ID=${tool('id')}`,
    '# <<< épingles',
    '',
  ].join('\n')
  const derived = SCRIPT.replace(PINNED_BLOCK, block).replace(KEYS_LINE, `var PUBLIC_KEYS = ['${lab.pair.publicHex}'];`)
  for (const real of ["'/usr/bin/curl'", "'/usr/bin/osascript'", "'/usr/bin/codesign'", "'/usr/sbin/spctl'", "'/usr/bin/open'", "SYSTEM_APPS='/Applications'", pinnedKeys()[0]!]) {
    if (derived.includes(real)) throw new Error(`la copie dérivée garde ${real}`)
  }
  return derived
}

function serve(lab: Lab, url: string, body: string | Uint8Array, code?: string) {
  const file = join(lab.net, encodeURIComponent(url))
  writeFileSync(file, body)
  if (code) writeFileSync(`${file}.code`, code)
}

function fail(lab: Lab, url: string, code: string) {
  writeFileSync(join(lab.net, `${encodeURIComponent(url)}.code`), code)
}

const catalogFile = (channel: 'stable' | 'latest') => (channel === 'latest' ? 'inser-catalog-latest.json' : 'inser-catalog.json')
const originUrl = (channel: 'stable' | 'latest' = 'stable') => `${RELEASES}${catalogFile(channel)}`
const archiveUrl = (version: string) => `${RELEASES}v${version}/inser-${TARGET}.tar.gz`

type Published = { version: string; build: string; archive: Buffer }

/** Publie dans le faux réseau du labo : l'archive et le catalogue signé du canal. */
function publish(lab: Lab, spec: BundleSpec & { channel?: 'stable' | 'latest'; archive?: Buffer; entry?: Partial<Release>; serveArchive?: Buffer }): Published {
  const build = spec.build ?? `${spec.version}+abc1234`
  const archive = spec.archive ?? tarGz(bundleEntries(spec))
  const release = { version: spec.version, build, size: archive.length, sha256: sha256(archive), ...spec.entry }
  serve(lab, originUrl(spec.channel), envelopeOf(catalogText([release]), lab.pair))
  serve(lab, archiveUrl(spec.version), spec.serveArchive ?? archive)
  return { version: spec.version, build, archive }
}

type Result = { code: number; out: string; err: string; all: string }

function spawnInstaller(lab: Lab, args: string[] = [], opts: { lang?: string; piped?: boolean } = {}) {
  const env = { HOME: lab.home, TMPDIR: `${lab.tmp}/`, PATH: '/usr/bin:/bin:/usr/sbin:/sbin', LANG: opts.lang ?? 'en_US.UTF-8' }
  return Bun.spawn(opts.piped ? ['/bin/sh', '-s', '--', ...args] : ['/bin/sh', lab.script, ...args], {
    cwd: lab.root,
    env,
    stdin: opts.piped ? Buffer.from(readFileSync(lab.script)) : 'ignore',
    stdout: 'pipe',
    stderr: 'pipe',
  })
}

async function finish(proc: ReturnType<typeof spawnInstaller>): Promise<Result> {
  const [out, err, code] = await Promise.all([new Response(proc.stdout).text(), new Response(proc.stderr).text(), proc.exited])
  return { code, out, err, all: out + err }
}

const install = (lab: Lab, args: string[] = [], opts: { lang?: string; piped?: boolean } = {}) => finish(spawnInstaller(lab, args, opts))

function snapshot(dir: string): string[] {
  const out: string[] = []
  const walk = (at: string, rel: string) => {
    for (const name of readdirSync(at).sort()) {
      const path = join(at, name)
      const relative = rel ? `${rel}/${name}` : name
      const stat = lstatSync(path)
      if (stat.isSymbolicLink()) out.push(`${relative} -> ${readlinkSync(path)}`)
      else if (stat.isDirectory()) {
        out.push(`${relative}/`)
        walk(path, relative)
      } else out.push(`${relative} ${(stat.mode & 0o7777).toString(8)} ${sha256(readFileSync(path))}`)
    }
  }
  if (existsSync(dir)) walk(dir, '')
  return out
}

const logLines = (lab: Lab, file: string): string[] => {
  const path = join(lab.state, file)
  return existsSync(path) ? readFileSync(path, 'utf8').split('\n').filter(Boolean) : []
}
const curlUrls = (lab: Lab) => logLines(lab, 'curl.log').map(line => (JSON.parse(line) as string[]).find(a => a.startsWith('https://'))!)
const installedVersion = (app: string) => /CFBundleShortVersionString<\/key><string>([^<]*)/.exec(readFileSync(join(app, 'Contents/Info.plist'), 'utf8'))?.[1]
const leftovers = (lab: Lab) => [...readdirSync(lab.apps), ...(existsSync(join(lab.home, 'Applications')) ? readdirSync(join(lab.home, 'Applications')) : [])].filter(n => n !== 'inser.app' && n !== 'Inser.app')

async function waitFor(path: string, ms = 20000) {
  const start = Date.now()
  while (!existsSync(path)) {
    if (Date.now() - start > ms) throw new Error(`attente dépassée : ${path}`)
    await Bun.sleep(25)
  }
}

/** Contrôles communs après chaque exécution : dossier temporaire vidé, doubles employés. */
function expectClean(lab: Lab) {
  expect(readdirSync(lab.tmp)).toEqual([])
  expect(leftovers(lab)).toEqual([])
}

const T = 60000

// --- Scénarios ----------------------------------------------------------------------------------

describe('installation de bout en bout (copie dérivée, doubles locaux)', () => {
  test('machine vierge : installe la dernière Stable dans /Applications et la lance', async () => {
    const lab = makeLab()
    const release = publish(lab, { version: '0.1.4' })
    const result = await install(lab)
    expect(result.code).toBe(0)
    expect(result.out).toContain('Inser 0.1.4 (0.1.4+abc1234) installed in')
    expect(result.out).toContain('from the signed catalog (Stable channel)')
    const app = join(lab.apps, 'Inser.app')
    expect(readdirSync(lab.apps)).toEqual(['Inser.app'])
    expect(installedVersion(app)).toBe('0.1.4')
    expect((lstatSync(join(app, 'Contents/MacOS/inser')).mode & 0o777).toString(8)).toBe('755')
    expect(readFileSync(join(app, 'Contents/MacOS/inser'), 'utf8')).toContain(release.build)
    expect(logLines(lab, 'open.log')).toEqual([app])
    expect(curlUrls(lab)).toEqual([originUrl(), archiveUrl('0.1.4')])
    const origin = JSON.parse(logLines(lab, 'curl.log')[0]!) as string[]
    expect(origin).toContain('Cache-Control: no-cache')
    expect(origin.join(' ')).not.toContain('github')
    expect(logLines(lab, 'osascript.log').length).toBe(1)
    expect(logLines(lab, 'spctl.log').length).toBe(1)
    expect(existsSync(join(lab.home, 'Applications'))).toBe(false)
    expectClean(lab)
  }, T)

  test('relancé : « déjà à jour », sans téléchargement, sans relance ni modification', async () => {
    const lab = makeLab()
    publish(lab, { version: '0.1.4' })
    expect((await install(lab)).code).toBe(0)
    const before = snapshot(lab.apps)
    const second = await install(lab)
    expect(second.code).toBe(0)
    expect(second.out).toContain('Inser 0.1.4 (0.1.4+abc1234) is already up to date in')
    expect(snapshot(lab.apps)).toEqual(before)
    expect(curlUrls(lab)).toEqual([originUrl(), archiveUrl('0.1.4'), originUrl()])
    expect(logLines(lab, 'open.log').length).toBe(1)
    const third = await install(lab, [], { lang: 'fr_FR.UTF-8' })
    expect(third.out).toContain('Inser 0.1.4 (0.1.4+abc1234) est déjà à jour dans')
    expect(third.out).toContain('(canal Stable)')
    expectClean(lab)
  }, T)

  test('curl | sh -s -- --channel latest : lit le catalogue Dernière, rien n’est lu sur l’entrée standard', async () => {
    const lab = makeLab()
    publish(lab, { version: '0.1.3' })
    publish(lab, { version: '0.2.0', build: '0.2.0+def5678', channel: 'latest' })
    const result = await install(lab, ['--channel', 'latest', '--no-launch'], { piped: true })
    expect(result.code).toBe(0)
    expect(result.out).toContain('Inser 0.2.0 (0.2.0+def5678) installed')
    expect(result.out).toContain('(Latest channel)')
    expect(result.out).toContain('choose Latest under Update channel')
    expect(curlUrls(lab)).toEqual([originUrl('latest'), archiveUrl('0.2.0')])
    expect(logLines(lab, 'open.log')).toEqual([])
    expectClean(lab)
  }, T)

  test.each(['Inser.app', 'inser.app'])('%s · mise à jour : remplace l’Inser de la même équipe, l’ancien n’est retiré qu’après vérification', async name => {
    const lab = makeLab()
    writeBundle(join(lab.apps, name), { version: '0.1.3', build: '0.1.3+1111111' })
    publish(lab, { version: '0.1.4' })
    const result = await install(lab)
    expect(result.code).toBe(0)
    expect(installedVersion(join(lab.apps, name))).toBe('0.1.4')
    const verifies = logLines(lab, 'codesign.log').map(l => JSON.parse(l) as string[]).filter(a => a.includes('--verify'))
    expect(verifies.at(-1)!.at(-1)).toBe(join(lab.apps, name))
    expect(readdirSync(lab.apps)).toEqual([name])
    expectClean(lab)
  }, T)

  test('Inser installé plus récent que le canal : gardé, rien n’est téléchargé', async () => {
    const lab = makeLab()
    writeBundle(join(lab.apps, 'inser.app'), { version: '0.2.0' })
    publish(lab, { version: '0.1.4' })
    const before = snapshot(lab.apps)
    const result = await install(lab)
    expect(result.code).toBe(0)
    expect(result.out).toContain('Inser 0.2.0 installed in')
    expect(result.out).toContain('is newer than 0.1.4')
    expect(snapshot(lab.apps)).toEqual(before)
    expect(curlUrls(lab)).toEqual([originUrl()])
    expectClean(lab)
  }, T)

  test('Latest installée pendant le téléchargement de Stable : relue sous le verrou, la plus récente est gardée', async () => {
    const lab = makeLab()
    const app = join(lab.apps, 'inser.app')
    writeBundle(app, { version: '0.1.3', build: '0.1.3+1111111' })
    publish(lab, { version: '0.1.4' })
    // L'installation Latest concurrente : son bundle prêt hors des dossiers d'apps du labo.
    const latest = join(lab.root, 'concurrent', 'inser.app')
    writeBundle(latest, { version: '0.2.0', build: '0.2.0+def5678' })
    const newer = snapshot(join(lab.root, 'concurrent'))
    writeFileSync(join(lab.state, 'on-archive.json'), JSON.stringify({ from: latest, to: app }))
    const result = await install(lab)
    expect(result.code).toBe(0)
    expect(existsSync(join(lab.state, 'on-archive.json'))).toBe(false)
    expect(curlUrls(lab)).toEqual([originUrl(), archiveUrl('0.1.4')])
    expect(result.out).toContain(`Inser 0.2.0 installed in ${app} is newer than 0.1.4 (Stable channel): it is kept.`)
    expect(installedVersion(app)).toBe('0.2.0')
    expect(snapshot(lab.apps)).toEqual(newer)
    expect(logLines(lab, 'open.log')).toEqual([])
    expectClean(lab)
  }, T)

  test('la série locale reste intacte face aux anciennes versions publiques', async () => {
    const lab = makeLab()
    const app = join(lab.apps, 'Inser.app')
    writeBundle(app, { version: '0.0.1', build: '0.0.1+dev' })
    publish(lab, { version: '0.1.4' })
    const before = snapshot(lab.apps)
    const result = await install(lab)
    expect(result.code).not.toBe(0)
    expect(result.err).toContain('local build')
    expect(curlUrls(lab)).toEqual([originUrl()])
    expect(snapshot(lab.apps)).toEqual(before)
    expectClean(lab)
  }, T)

  test('même build installée pendant le téléchargement : déjà à jour sous le verrou, rien n’est remplacé', async () => {
    const lab = makeLab()
    const app = join(lab.apps, 'inser.app')
    writeBundle(app, { version: '0.1.3', build: '0.1.3+1111111' })
    publish(lab, { version: '0.1.4' })
    const same = join(lab.root, 'concurrent', 'inser.app')
    writeBundle(same, { version: '0.1.4', binary: '#!/bin/sh\n# inser 0.1.4+abc1234 (concurrente)\nexit 0\n' })
    const placed = snapshot(join(lab.root, 'concurrent'))
    writeFileSync(join(lab.state, 'on-archive.json'), JSON.stringify({ from: same, to: app }))
    const result = await install(lab, [], { lang: 'fr_FR.UTF-8' })
    expect(result.code).toBe(0)
    expect(result.out).toContain(`Inser 0.1.4 (0.1.4+abc1234) est déjà à jour dans ${app} (canal Stable).`)
    expect(snapshot(lab.apps)).toEqual(placed)
    expect(logLines(lab, 'open.log')).toEqual([])
    expectClean(lab)
  }, T)

  test('autre version plus ancienne installée pendant le téléchargement : refus, rien n’est remplacé', async () => {
    const lab = makeLab()
    const app = join(lab.apps, 'inser.app')
    writeBundle(app, { version: '0.1.3', build: '0.1.3+1111111' })
    publish(lab, { version: '0.1.4' })
    const other = join(lab.root, 'concurrent', 'inser.app')
    writeBundle(other, { version: '0.1.2', build: '0.1.2+2222222' })
    const placed = snapshot(join(lab.root, 'concurrent'))
    writeFileSync(join(lab.state, 'on-archive.json'), JSON.stringify({ from: other, to: app }))
    const result = await install(lab)
    expect(result.code).toBe(1)
    expect(result.err).toContain(`${app} changed during the installation; run again.`)
    expect(snapshot(lab.apps)).toEqual(placed)
    expectClean(lab)
  }, T)

  test('même version mais signée ad hoc : réparée par la version signée Developer ID', async () => {
    const lab = makeLab()
    writeBundle(join(lab.apps, 'inser.app'), { version: '0.1.4', signature: 'adhoc' })
    publish(lab, { version: '0.1.4' })
    const result = await install(lab)
    expect(result.code).toBe(0)
    expect(readFileSync(join(lab.apps, 'inser.app/Contents/Resources/test-signature'), 'utf8')).toContain('developer-id')
    expectClean(lab)
  }, T)

  test('/Applications non inscriptible : installe dans ~/Applications, créé', async () => {
    const lab = makeLab()
    publish(lab, { version: '0.1.4' })
    chmodSync(lab.apps, 0o555)
    const result = await install(lab)
    expect(result.code).toBe(0)
    expect(installedVersion(join(lab.home, 'Applications/Inser.app'))).toBe('0.1.4')
    expect(readdirSync(lab.apps)).toEqual([])
    expect(logLines(lab, 'open.log')).toEqual([join(lab.home, 'Applications/Inser.app')])
    expectClean(lab)
  }, T)

  test('terminal sous Rosetta sur Mac à puce Apple : accepté', async () => {
    const lab = makeLab()
    publish(lab, { version: '0.1.4' })
    writeFileSync(join(lab.state, 'arch'), 'x86_64\n')
    writeFileSync(join(lab.state, 'arm64'), '1\n')
    expect((await install(lab)).code).toBe(0)
  }, T)

  test('503 sur R2 : aucun repli ni téléchargement d’archive', async () => {
    const lab = makeLab()
    fail(lab, originUrl(), '503')
    const result = await install(lab)
    expect(result.code).toBe(1)
    expect(result.err).toContain('HTTP 503')
    expect(curlUrls(lab)).toEqual([originUrl()])
  }, T)
})

describe('refus avant toute modification', () => {
  async function refused(lab: Lab, expected: string | RegExp, args: string[] = [], code = 1) {
    const before = [snapshot(lab.apps), snapshot(lab.home)]
    const result = await install(lab, args)
    expect(result.code).toBe(code)
    if (typeof expected === 'string') expect(result.err).toContain(expected)
    else expect(result.err).toMatch(expected)
    expect([snapshot(lab.apps), snapshot(lab.home)]).toEqual(before)
    expect(logLines(lab, 'open.log')).toEqual([])
    expect(readdirSync(lab.tmp)).toEqual([])
    return result
  }

  test('macOS non arm64, autre système, root', async () => {
    const lab = makeLab()
    publish(lab, { version: '0.1.4' })
    writeFileSync(join(lab.state, 'arch'), 'x86_64\n')
    await refused(lab, 'Inser requires a Mac with Apple silicon (this Mac: x86_64)')
    writeFileSync(join(lab.state, 'arch'), 'arm64\n')
    writeFileSync(join(lab.state, 'os'), 'Linux\n')
    await refused(lab, 'Inser is published for macOS only (this system: Linux)')
    writeFileSync(join(lab.state, 'os'), 'Darwin\n')
    writeFileSync(join(lab.state, 'uid'), '0\n')
    await refused(lab, 'do not run the installer as root or with sudo')
    expect(curlUrls(lab)).toEqual([])
  }, T)

  test('arguments inattendus', async () => {
    const lab = makeLab()
    await refused(lab, 'unexpected argument: --channel beta', ['--channel', 'beta'], 2)
    await refused(lab, 'unexpected argument: --force', ['--force'], 2)
    expect(curlUrls(lab)).toEqual([])
  }, T)

  test('catalogue vide : non publié (404) ou sans version pour ce Mac', async () => {
    const lab = makeLab()
    await refused(lab, 'the Stable channel has no published catalog: nothing to install')
    expect(curlUrls(lab)).toEqual([originUrl()])
    serve(lab, originUrl(), envelopeOf(catalogText([entry('0.1.4', { target: 'x86_64-apple-darwin' })]), lab.pair))
    await refused(lab, 'the Stable channel has no release for this Mac (aarch64-apple-darwin): nothing to install')
  }, T)

  test('signature invalide : rien n’est téléchargé ni installé, l’Inser en place reste', async () => {
    const lab = makeLab()
    writeBundle(join(lab.apps, 'inser.app'), { version: '0.1.3' })
    publish(lab, { version: '0.1.4' })
    serve(lab, originUrl(), envelopeOf(catalogText([entry('0.1.4')]), keyPair()))
    await refused(lab, 'invalid catalog signature: nothing was installed')
    expect(curlUrls(lab)).toEqual([originUrl()])
  }, T)

  test('catalogue illisible, entrées invalides, entrée douteuse, réseau coupé', async () => {
    const lab = makeLab()
    serve(lab, originUrl(), 'pas du json')
    await refused(lab, 'unreadable or unsupported catalog (envelope)')
    serve(lab, originUrl(), envelopeOf(catalogText([entry('0.1.4', { build: 'x' })]), lab.pair))
    await refused(lab, 'the catalog has no valid entry for aarch64-apple-darwin')
    serve(lab, originUrl(), envelopeOf(catalogText([entry('0.1.4', { url: `${RELEASES}v0.1.4/x.tar.gz` })]), lab.pair))
    await refused(lab, 'unexpected version or address')
    fail(lab, originUrl(), '000')
    await refused(lab, 'could not read the catalog (HTTP 000, curl 6)')
  }, T)

  test('cible ambiguë, lien symbolique, autre app, dossier utilisateur lié', async () => {
    const lab = makeLab()
    publish(lab, { version: '0.1.4' })
    writeBundle(join(lab.apps, 'inser.app'), { version: '0.1.3' })
    writeBundle(join(lab.home, 'Applications/Inser.app'), { version: '0.1.3' })
    await refused(lab, /Inser is installed in both .* keep only one/)
    rmSync(join(lab.home, 'Applications'), { recursive: true })
    rmSync(join(lab.apps, 'inser.app'), { recursive: true })
    writeBundle(join(lab.root, 'elsewhere/inser.app'), { version: '0.1.3' })
    const { symlinkSync } = await import('node:fs')
    symlinkSync(join(lab.root, 'elsewhere/inser.app'), join(lab.apps, 'inser.app'))
    await refused(lab, 'is a symbolic link; it is left untouched')
    rmSync(join(lab.apps, 'inser.app'))
    writeBundle(join(lab.apps, 'inser.app'), { version: '9.9.9', id: 'com.example.other' })
    await refused(lab, 'another application is installed as')
    rmSync(join(lab.apps, 'inser.app'), { recursive: true })
    writeBundle(join(lab.apps, 'inser.app'), { version: 'beta' })
    await refused(lab, 'cannot compare the installed version (beta) with 0.1.4')
    rmSync(join(lab.apps, 'inser.app'), { recursive: true })
    symlinkSync(join(lab.root, 'elsewhere'), join(lab.home, 'Applications'))
    await refused(lab, 'Applications is a symbolic link; nothing was installed')
  }, T)

  test('Inser ouvert, remplacement de sa mise à jour en cours ou inachevé, ps refusé', async () => {
    const lab = makeLab()
    writeBundle(join(lab.apps, 'inser.app'), { version: '0.1.3' })
    publish(lab, { version: '0.1.4' })
    writeFileSync(join(lab.state, 'ps.txt'), `/sbin/launchd\n${lab.apps}/inser.app/Contents/MacOS/inser --agents\n`)
    await refused(lab, 'Inser is running; quit it, then run the installer again')
    writeFileSync(join(lab.state, 'ps.txt'), `/sbin/launchd\n${lab.apps}/Inser.app/Contents/MacOS/inser\n`)
    await refused(lab, 'Inser is running; quit it, then run the installer again')
    writeFileSync(join(lab.state, 'ps.txt'), '/sbin/launchd\n/bin/sh /Users/x/Library/Application Support/inser/local/app-update/swap.sh 1 2\n')
    await refused(lab, 'an Inser update is being applied')
    rmSync(join(lab.state, 'ps.txt'))
    for (const name of ['Inser.app.swap.abcdefgh', 'inser.app.swap.abcdefgh']) {
      mkdirSync(join(lab.apps, name))
      await refused(lab, 'an Inser update did not finish')
      rmSync(join(lab.apps, name), { recursive: true })
    }
    writeFileSync(join(lab.state, 'ps-fail'), '')
    await refused(lab, 'could not list processes to make sure Inser is closed')
    expect(curlUrls(lab).filter(u => u === archiveUrl('0.1.4'))).toEqual([])
  }, T)

  test('archive différente du catalogue (SHA-256, taille) : refus avant extraction', async () => {
    const lab = makeLab()
    const good = tarGz(bundleEntries({ version: '0.1.4' }))
    const other = Buffer.from(good)
    other[other.length - 9]! ^= 1
    publish(lab, { version: '0.1.4', archive: good, serveArchive: other })
    await refused(lab, 'the downloaded archive does not match the signed catalog')
    publish(lab, { version: '0.1.4', archive: good, serveArchive: Buffer.concat([good, Buffer.from('x')]) })
    await refused(lab, 'could not download')
  }, T)

  test('archive incohérente : lien, lien dur, chemin qui sort, autre racine, AppleDouble, vide', async () => {
    const cases: [TarEntry[], string | RegExp][] = [
      [bundleEntries({ version: '0.1.4', extra: [{ name: 'inser.app/Contents/Resources/link', type: '2', link: '/etc/passwd' }] }), 'contains a link, a special file or unsafe permissions'],
      [bundleEntries({ version: '0.1.4', extra: [{ name: 'inser.app/Contents/Resources/hard', type: '1', link: 'inser.app/Contents/Info.plist' }] }), 'contains a link, a special file or unsafe permissions'],
      [bundleEntries({ version: '0.1.4', extra: [{ name: 'inser.app/../escape.txt', data: 'x' }] }), 'entry rejected in the archive: inser.app/../escape.txt'],
      [bundleEntries({ version: '0.1.4', extra: [{ name: 'README', data: 'x' }] }), 'unexpected entry in the archive: README'],
      // Le tar de macOS lit lui-même les entrées AppleDouble : une entrée non conforme est déjà
      // refusée à la lecture des noms ; conforme, elle l'est par le contrôle des noms.
      [bundleEntries({ version: '0.1.4', extra: [{ name: 'inser.app/Contents/._Info.plist', data: 'x' }] }), /entry rejected in the archive: Inser\.app\/Contents\/\._Info\.plist|unreadable archive: tar: /],
      [[], 'empty archive'],
    ]
    for (const [entries, message] of cases) {
      const lab = makeLab()
      publish(lab, { version: '0.1.4', archive: tarGz(entries) })
      await refused(lab, message)
      expect(existsSync(join(lab.root, 'escape.txt'))).toBe(false)
      expect(existsSync(join(lab.tmp, 'escape.txt'))).toBe(false)
    }
  }, T * 2)

  test('identité, version, build et exécutable de l’archive', async () => {
    const cases: [BundleSpec, string][] = [
      [{ version: '0.1.4', id: 'com.example.other' }, 'the archive contains com.example.other, not dev.inser.app'],
      [{ version: '0.1.4', extra: [] , binary: '#!/bin/sh\n# inser 0.1.4+fffffff\n' }, 'is not build 0.1.4+abc1234'],
      [{ version: '0.1.4', exeMode: 0o644 }, 'Contents/MacOS/inser missing or not executable'],
    ]
    for (const [spec, message] of cases) {
      const lab = makeLab()
      publish(lab, spec)
      await refused(lab, message)
    }
    const lab = makeLab()
    const archive = tarGz(bundleEntries({ version: '0.1.5' }))
    publish(lab, { version: '0.1.4', archive })
    await refused(lab, 'the archive contains version 0.1.5, the catalog announces 0.1.4')
  }, T * 2)

  test('signature : ad hoc, cassée, autre identifiant, sans runtime ni horodatage, non notarisée, autre équipe', async () => {
    const cases: [string, string, boolean][] = [
      ['adhoc', 'is signed ad hoc; Developer ID Application expected', false],
      [`broken ${TEAM} notarized`, 'the signature of the downloaded Inser does not verify', false],
      [`developer-id ${TEAM} notarized wrong-id`, 'is signed as com.example.other, not dev.inser.app', false],
      [`developer-id ${TEAM} notarized no-runtime`, 'lacks the hardened runtime', false],
      [`developer-id ${TEAM} notarized no-timestamp`, 'has no secure timestamp', false],
      [`developer-id ${TEAM} unnotarized`, 'macOS rejected the downloaded Inser', false],
      ['developer-id TEAMBBBBBB notarized', 'signed by team TEAMBBBBBB, the installed one by TEAMAAAAAA', true],
    ]
    for (const [signature, message, withOld] of cases) {
      const lab = makeLab()
      if (withOld) writeBundle(join(lab.apps, 'inser.app'), { version: '0.1.3' })
      publish(lab, { version: '0.1.4', signature })
      await refused(lab, message)
    }
  }, T * 2)

  test('installation concurrente : dossier de travail d’un processus vivant', async () => {
    const lab = makeLab()
    publish(lab, { version: '0.1.4' })
    mkdirSync(join(lab.apps, '.inser-install'), { mode: 0o700 })
    writeFileSync(join(lab.apps, '.inser-install/owner'), `${process.pid}\n`)
    writeFileSync(join(lab.apps, '.inser-install/journal'), 'stage\n')
    await refused(lab, `another installation is running (process ${process.pid}`)
  }, T)
})

describe('échec, interruption et reprise du remplacement', () => {
  test('vérification ratée après la mise en place : l’ancien Inser revient intact', async () => {
    const lab = makeLab()
    const app = join(lab.apps, 'inser.app')
    writeBundle(app, { version: '0.1.3', build: '0.1.3+1111111' })
    const before = snapshot(lab.apps)
    publish(lab, { version: '0.1.4' })
    writeFileSync(join(lab.state, 'fail-verify'), app)
    const result = await install(lab)
    expect(result.code).toBe(1)
    expect(result.err).toContain('the installed copy does not verify')
    expect(result.err).toContain(`The previous Inser was restored in ${app}`)
    expect(snapshot(lab.apps)).toEqual(before)
    expect(logLines(lab, 'open.log')).toEqual([])
    expectClean(lab)
  }, T)

  test('première installation ratée après la mise en place : rien ne reste', async () => {
    const lab = makeLab()
    publish(lab, { version: '0.1.4' })
    writeFileSync(join(lab.state, 'fail-verify'), join(lab.apps, 'Inser.app'))
    const result = await install(lab)
    expect(result.code).toBe(1)
    expect(readdirSync(lab.apps)).toEqual([])
    expectClean(lab)
  }, T)

  test('interruption (SIGTERM) pendant la vérification finale : l’ancien Inser revient', async () => {
    const lab = makeLab()
    const app = join(lab.apps, 'inser.app')
    writeBundle(app, { version: '0.1.3', build: '0.1.3+1111111' })
    const before = snapshot(lab.apps)
    publish(lab, { version: '0.1.4' })
    writeFileSync(join(lab.state, 'hang-verify'), app)
    const proc = spawnInstaller(lab)
    await waitFor(join(lab.state, 'verify-reached'))
    expect(installedVersion(app)).toBe('0.1.4')
    proc.kill('SIGTERM')
    writeFileSync(join(lab.state, 'release'), '')
    const result = await finish(proc)
    expect(result.code).toBe(143)
    expect(result.err).toContain(`The previous Inser was restored in ${app}`)
    expect(snapshot(lab.apps)).toEqual(before)
    expect(logLines(lab, 'open.log')).toEqual([])
    expectClean(lab)
  }, T)

  test.each(['Inser.app', 'inser.app'])('%s · processus tué (SIGKILL) entre les deux : la relance remet l’ancien, puis installe', async name => {
    const lab = makeLab()
    const app = join(lab.apps, name)
    writeBundle(app, { version: '0.1.3', build: '0.1.3+1111111' })
    const old = snapshot(app)
    publish(lab, { version: '0.1.4' })
    writeFileSync(join(lab.state, 'hang-verify'), app)
    const proc = spawnInstaller(lab)
    await waitFor(join(lab.state, 'verify-reached'))
    proc.kill('SIGKILL')
    writeFileSync(join(lab.state, 'release'), '')
    await finish(proc)
    // Un processus tué ne nettoie rien : son dossier temporaire privé reste (jamais effacé par
    // motif à la relance, il peut appartenir à une installation concurrente).
    const killedTmp = readdirSync(lab.tmp)
    expect(killedTmp.length).toBe(1)
    expect(killedTmp[0]).toMatch(/^inser-install\.[A-Za-z0-9]{8}$/)
    rmSync(join(lab.tmp, killedTmp[0]!), { recursive: true })
    const work = join(lab.apps, '.inser-install')
    expect(readFileSync(join(work, 'journal'), 'utf8')).toBe('swap\n')
    expect(snapshot(join(work, 'previous', name))).toEqual(old)
    rmSync(join(lab.state, 'hang-verify'))
    // La reprise seule (catalogue retiré) : l'ancien revient, puis le refus du catalogue.
    const catalog = readFileSync(join(lab.net, encodeURIComponent(originUrl())))
    rmSync(join(lab.net, encodeURIComponent(originUrl())))
    const recovered = await install(lab)
    expect(recovered.code).toBe(1)
    expect(recovered.err).toContain(`An interrupted installation was undone: the previous Inser is back in ${app}`)
    expect(snapshot(app)).toEqual(old)
    expect(existsSync(work)).toBe(false)
    serve(lab, originUrl(), catalog)
    const again = await install(lab)
    expect(again.code).toBe(0)
    expect(installedVersion(app)).toBe('0.1.4')
    expect(readdirSync(lab.apps)).toEqual([name])
    expectClean(lab)
  }, T)

  test('dossier de travail abandonné avant le remplacement (processus disparu) : retiré, installation faite', async () => {
    const lab = makeLab()
    publish(lab, { version: '0.1.4' })
    const work = join(lab.apps, '.inser-install')
    mkdirSync(join(work, 'new/inser.app'), { recursive: true, mode: 0o700 })
    writeFileSync(join(work, 'owner'), '99999\n')
    writeFileSync(join(work, 'journal'), 'stage\n')
    const result = await install(lab)
    expect(result.code).toBe(0)
    expect(installedVersion(join(lab.apps, 'Inser.app'))).toBe('0.1.4')
    expectClean(lab)
  }, T)

  test('reprise : une autre installation sous un nom de casse différente est préservée avec la sauvegarde', async () => {
    const lab = makeLab()
    const work = join(lab.apps, '.inser-install')
    writeBundle(join(work, 'previous/inser.app'), { version: '0.1.3' })
    writeFileSync(join(work, 'journal'), 'swap\n')
    writeBundle(join(lab.apps, 'Inser.app'), { version: '0.1.4' })
    const before = snapshot(lab.apps)
    const result = await install(lab)
    expect(result.code).toBe(1)
    expect(result.err).toContain('Inser.app appeared during the installation')
    expect(snapshot(lab.apps)).toEqual(before)
    expect(curlUrls(lab)).toEqual([])
  }, T)

  test('dossier de travail au journal inconnu : refus, laissé tel quel', async () => {
    const lab = makeLab()
    publish(lab, { version: '0.1.4' })
    const work = join(lab.apps, '.inser-install')
    mkdirSync(work, { mode: 0o700 })
    writeFileSync(join(work, 'owner'), '99999\n')
    writeFileSync(join(work, 'journal'), 'autre\n')
    const result = await install(lab)
    expect(result.code).toBe(1)
    expect(result.err).toContain('has an unknown journal; inspect it before running again')
    expect(readFileSync(join(work, 'journal'), 'utf8')).toBe('autre\n')
    expect(curlUrls(lab)).toEqual([])
  }, T)
})
