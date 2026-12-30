// bun packaging/preview-macos.ts <dossier Orcharness local> <nouveau dossier>
// Copie macOS isolée, sans signature de distribution, installation ou publication.
import assert from 'node:assert/strict'
import { copyFileSync, existsSync, lstatSync, mkdirSync, mkdtempSync, readFileSync, readdirSync, renameSync, rmSync, writeFileSync } from 'node:fs'
import { dirname, join, resolve } from 'node:path'
import { BUNDLE_ICON, NOTICES, VOICE_BUILD, prepareBundle, readLockVersion, readTomlVersion, sharedVersion } from '../scripts-release'
import { helperSignatures, packagerConfig, withHelpers } from './macos'

const root = resolve(import.meta.dir, '..')
const identifier = 'dev.inser.app.preview'
const target = 'aarch64-apple-darwin'
const text = (path: string) => readFileSync(path, 'utf8')
const protocol = JSON.parse(text(join(root, 'crates/inser-agents/src/harness/drift_tests/orcharness.json'))).protocol
const programs = ['bin/orcharness-kerneld', 'bin/orcharness-bash', 'bin/orcharness-kernel-claude-sdk']
const files = [...programs, 'bin/bridge.json', 'LICENSE', 'LICENSE.models-dev', 'NOTICE']
const hash = (file: string) => new Bun.CryptoHasher('sha256').update(readFileSync(file)).digest('hex')

/** Seuls les sept fichiers attendus sont copiés. Ne jamais exécuter un programme
 * du dossier source pour obtenir sa version. Le dossier doit provenir d'une compilation locale. */
export function verifyPackage(dir: string, version: string) {
  assert(sharedVersion(version), 'Version de 0.1.5 à 0.1.999 attendue')
  assert(lstatSync(dir).isDirectory() && lstatSync(join(dir, 'bin')).isDirectory(), 'Dossier Orcharness local attendu')
  const manifest = join(dir, 'harness.json')
  assert(lstatSync(manifest).isFile(), 'Manifeste absent')
  const pkg = JSON.parse(text(manifest))
  assert.equal(pkg.id, 'orcharness')
  assert.equal(pkg.format, 1)
  assert.equal(pkg.target, target)
  assert.equal(pkg.rpcProtocol, protocol)
  assert.equal(pkg.launch?.program, programs[0])
  assert.equal(pkg.launch?.protocol, 1)
  assert.deepEqual(pkg.launch.args ?? [], [])
  assert.equal(pkg.version.split('+')[0], version, 'Orcharness doit avoir la version choisie pour cet essai')
  assert.match(pkg.version, /^[\d.]+\+[a-f0-9]{7,40}(?:\.dirty\.\d{8}T\d{6})?$/)
  assert.deepEqual(Object.keys(pkg.files).sort(), files.slice().sort(), 'Composition du paquet inattendue')
  assert.deepEqual(readdirSync(dir).sort(), ['LICENSE', 'LICENSE.models-dev', 'NOTICE', 'bin', 'harness.json'])
  assert.deepEqual(readdirSync(join(dir, 'bin')).map(name => 'bin/' + name).sort(), [...programs, 'bin/bridge.json'].sort())
  for (const file of files) {
    const path = join(dir, file)
    const stat = lstatSync(path)
    assert(stat.isFile(), file + ' doit être un fichier ordinaire')
    assert.equal(pkg.files[file].executable, programs.includes(file), file)
    assert.equal(!!(stat.mode & 0o111), programs.includes(file), file)
    assert.equal(hash(path), pkg.files[file].sha256, 'Empreinte invalide pour ' + file)
  }
  return hash(manifest)
}

// La version courte de macOS est numérique. Inser conserve aussi la révision
// réelle dans le binaire, uniquement pour une paire issue de sources propres.
export function previewBuild(version: string, head: string, dirty: boolean, packageVersion: string) {
  assert.match(head, /^[a-f0-9]{40}$/)
  assert.equal(packageVersion.split('+')[0], version)
  return version + '+' + (dirty || packageVersion.includes('.dirty.') ? 'dev' : head.slice(0, 7))
}

/** L'app de l'aperçu : ses chemins sont absolus, sa configuration est écrite hors du dépôt. */
export const previewConfig = (config: any, tmp: string, targetDir: string) => withHelpers({
  ...config, identifier, formats: ['app'], 'out-dir': tmp, 'binaries-dir': join(targetDir, 'release'),
  icons: config.icons.map((name: string) => resolve(root, 'packaging', name)),
  resources: [],
})

/** Les programmes de la voix d'abord, puis l'app qui les scelle. */
export const previewSignatures = (app: string) => [...helperSignatures(app), ['codesign', '--force', '--sign', '-', app]]

function build(source: string, out: string) {
  assert(process.platform === 'darwin' && process.arch === 'arm64', 'Mac Apple Silicon requis')
  assert(!existsSync(out), 'Choisir un nouveau dossier de sortie')
  const config = packagerConfig()
  const version = config.version
  assert.equal(version, readTomlVersion(text(join(root, 'Cargo.toml')), 'workspace.package'))
  assert.equal(version, readLockVersion(text(join(root, 'Cargo.lock'))))
  const digest = verifyPackage(source, version)
  const targetDir = resolve(process.env.CARGO_TARGET_DIR || join(root, 'target/preview'))
  const env = {
    PATH: process.env.PATH, HOME: process.env.HOME, TMPDIR: process.env.TMPDIR,
    CARGO_HOME: process.env.CARGO_HOME, RUSTUP_HOME: process.env.RUSTUP_HOME,
    CARGO_TARGET_DIR: targetDir, CARGO_BUILD_JOBS: process.env.CARGO_BUILD_JOBS,
    INSER_PREVIEW_MANIFEST_SHA256: digest,
  }
  function run(args: string[], extra: Record<string, string> = {}) {
    const result = Bun.spawnSync(args, { cwd: root, env: { ...env, ...extra }, stderr: 'inherit', stdout: 'pipe' })
    if (result.exitCode !== 0) throw new Error('Échec de ' + args[0] + ' (' + result.exitCode + ')')
    return result.stdout.toString().trim()
  }
  const revision = () => run(['git', 'rev-parse', 'HEAD'])
  const dirty = () => run(['git', 'status', '--porcelain', '--untracked-files=normal']) !== ''
  const head = revision()
  const buildId = previewBuild(version, head, dirty(), JSON.parse(text(join(source, 'harness.json'))).version)
  run(['cargo', 'build', '--offline', '--locked', '--release', '-p', 'inser-app', '--features', 'local-preview', '--bin', 'inser'],
    { INSER_BUILD: buildId })
  run(['cargo', 'build', '--offline', ...VOICE_BUILD])
  mkdirSync(dirname(out), { recursive: true })
  const tmp = mkdtempSync(out + '.partial-')
  try {
    const path = join(tmp, 'inser-preview.packager.json')
    writeFileSync(path, JSON.stringify(previewConfig(config, tmp, targetDir)))
    run(['cargo', 'packager', '--config', path, '--formats', 'app'])
    rmSync(path)
    const app = join(tmp, 'Inser.app')
    const resources = join(app, 'Contents/Resources')
    for (const [file, dest] of Object.entries(NOTICES)) {
      mkdirSync(dirname(join(resources, dest)), { recursive: true })
      copyFileSync(join(root, file), join(resources, dest))
    }
    const bundled = join(resources, 'orcharness')
    mkdirSync(join(bundled, 'bin'), { recursive: true })
    for (const name of [...files, 'harness.json']) copyFileSync(join(source, name), join(bundled, name))
    assert.equal(verifyPackage(bundled, version), digest, 'Le paquet a changé pendant la copie')
    assert(readFileSync(join(app, 'Contents/MacOS/inser')).includes(buildId), 'Identité de compilation absente du binaire')
    if (!buildId.endsWith('+dev')) assert(head === revision() && !dirty(), 'Les sources ont changé pendant la compilation')
    prepareBundle(app, version, readFileSync(join(root, BUNDLE_ICON)))
    const plist = join(app, 'Contents/Info.plist')
    assert.equal(run(['plutil', '-extract', 'CFBundleIdentifier', 'raw', '-o', '-', plist]), identifier)
    for (const signature of previewSignatures(app)) run(signature)
    run(['codesign', '--verify', '--deep', '--strict', app])
    assert.equal(verifyPackage(bundled, version), digest, 'La signature a modifié le paquet')
    assert(!existsSync(out), 'Le dossier de sortie existe déjà')
    renameSync(tmp, out)
    console.log(join(out, 'Inser.app'))
  } finally {
    rmSync(tmp, { recursive: true, force: true })
  }
}

if (import.meta.main) {
  const [source, out, ...extra] = process.argv.slice(2)
  if (!source || !out || extra.length) throw new Error('bun packaging/preview-macos.ts <dossier Orcharness local> <nouveau dossier>')
  build(resolve(source), resolve(out))
}
