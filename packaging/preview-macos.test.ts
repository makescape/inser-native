import { afterEach, expect, test } from 'bun:test'
import { chmodSync, mkdirSync, mkdtempSync, rmSync, symlinkSync, writeFileSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { join } from 'node:path'
import { packagerConfig } from './macos'
import { previewBuild, previewConfig, previewSignatures, verifyPackage } from './preview-macos'

const parents: string[] = []
afterEach(() => {
  for (const dir of parents.splice(0)) rmSync(dir, { recursive: true, force: true })
})

test('seule une paire propre affiche la révision Inser dans la préversion', () => {
  const head = 'abc01234'.repeat(5)
  const host = '0.1.5+123abcd'
  expect(previewBuild('0.1.5', head, false, host)).toBe('0.1.5+abc0123')
  expect(previewBuild('0.1.5', head, true, host)).toBe('0.1.5+dev')
  expect(previewBuild('0.1.5', head, false, host + '.dirty.20261221T093000')).toBe('0.1.5+dev')
  expect(() => previewBuild('0.1.5', 'abc', false, host)).toThrow()
  expect(() => previewBuild('0.1.6', head, false, host)).toThrow()
})

test('la préversion embarque et signe les deux programmes de la voix, chacun sous son identité', () => {
  const config = previewConfig(packagerConfig(), '/sortie', '/cible')
  expect(config.binaries).toEqual([{ path: 'inser', main: true }, { path: 'inser-voice' }, { path: 'inser-speech' }])
  expect([config.identifier, config['binaries-dir']]).toEqual(['dev.inser.app.preview', '/cible/release'])
  const root = join(import.meta.dir, '..')
  const helper = (name: string) => ['codesign', '--force', '--sign', '-', '--identifier', `dev.inser.app.${name}`,
    '--entitlements', join(root, `packaging/inser-${name}.entitlements`), `/Inser.app/Contents/MacOS/inser-${name}`]
  // L'app en dernier : sa signature scelle les leurs.
  expect(previewSignatures('/Inser.app')).toEqual([helper('voice'), helper('speech'), ['codesign', '--force', '--sign', '-', '/Inser.app']])
})

function fixture() {
  const parent = mkdtempSync(join(tmpdir(), 'inser-preview-'))
  parents.push(parent)
  const dir = join(parent, 'orcharness')
  mkdirSync(join(dir, 'bin'), { recursive: true })
  const files: Record<string, { executable: boolean, sha256: string }> = {}
  for (const name of ['LICENSE', 'LICENSE.models-dev', 'NOTICE', 'bin/bridge.json',
    'bin/orcharness-kerneld', 'bin/orcharness-bash', 'bin/orcharness-kernel-claude-sdk']) {
    const executable = name.startsWith('bin/orcharness-')
    writeFileSync(join(dir, name), name)
    chmodSync(join(dir, name), executable ? 0o755 : 0o644)
    files[name] = { executable, sha256: new Bun.CryptoHasher('sha256').update(name).digest('hex') }
  }
  const manifest = {
    format: 1, id: 'orcharness', target: 'aarch64-apple-darwin', version: '0.1.5+9a6a084',
    rpcProtocol: 4, launch: { protocol: 1, program: 'bin/orcharness-kerneld' }, files,
  }
  const save = () => writeFileSync(join(dir, 'harness.json'), JSON.stringify(manifest))
  save()
  return { dir, manifest, save }
}

test('la préversion ne lit que le paquet local exact, sans lancer ses fichiers', () => {
  const { dir, manifest, save } = fixture()
  expect(verifyPackage(dir, '0.1.5')).toBe(new Bun.CryptoHasher('sha256').update(JSON.stringify(manifest)).digest('hex'))
  manifest.version = '0.1.999+9a6a084.dirty.20261221T113200'
  save()
  expect(verifyPackage(dir, '0.1.999')).toHaveLength(64)
  for (const v of ['0.0.2', '0.1.4', '0.1.05', '0.1.1000', '0.1.5+dev', '0.1.5']) {
    expect(() => verifyPackage(dir, v)).toThrow()
  }
})

test('le paquet doit livrer les bons hôtes, leur mode, leur protocole et leurs empreintes', () => {
  for (const change of ['cible', 'métadonnées', 'protocole', 'arguments', 'lancement', 'version', 'manquant', 'altéré', 'supplément']) {
    const { dir, manifest, save } = fixture()
    const bash = 'bin/orcharness-bash'
    switch (change) {
      case 'cible': manifest.target = 'x86_64-unknown-linux-gnu'; break
      case 'métadonnées': manifest.files[bash]!.executable = false; break
      case 'protocole': manifest.rpcProtocol--; break
      case 'arguments': Object.assign(manifest.launch, { args: ['--data', '/tmp'] }); break
      case 'lancement': manifest.launch.program = bash; break
      case 'version': manifest.version = '0.1.5+bad'; break
      case 'manquant': delete manifest.files[bash]; rmSync(join(dir, bash)); break
      case 'altéré': writeFileSync(join(dir, bash), '!'); break
      case 'supplément': writeFileSync(join(dir, 'bin/extra'), ''); break
    }
    save()
    expect(() => verifyPackage(dir, '0.1.5')).toThrow()
  }
})

test('un lien vers un fichier de même empreinte ne peut pas se glisser dans le bundle', () => {
  const { dir } = fixture()
  const file = join(dir, 'NOTICE')
  const outside = join(dir, '..', 'copie')
  writeFileSync(outside, 'NOTICE')
  rmSync(file)
  symlinkSync(outside, file)
  expect(() => verifyPackage(dir, '0.1.5')).toThrow('fichier ordinaire')
})
