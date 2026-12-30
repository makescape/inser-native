// bun packaging/macos.ts : Inser.app et son image .dmg, depuis target/release (`make package`).
// Sans signature de distribution. L'aperçu (preview-macos.ts) partage la composition de l'app.
import { readFileSync } from 'node:fs'
import { join, resolve } from 'node:path'
import { SPEECH, VOICE } from '../scripts-release'

const root = resolve(import.meta.dir, '..')
/** L'écoute de la dictée et la lecture à voix haute : Inser les cherche à côté de lui. */
const HELPERS = [VOICE, SPEECH]

/** Packager.toml ne nomme qu'inser : Windows et Linux n'ont pas ces deux programmes. */
export function withHelpers(config: any) {
  return { ...config, binaries: [...config.binaries, ...HELPERS.map(({ file }) => ({ path: file }))] }
}

/** Une signature locale par programme, sous son identifiant et avec sa seule autorisation. L'app, qui les scelle, se signe après. */
export function helperSignatures(app: string) {
  return HELPERS.map(({ file, id, entitlements }) =>
    ['codesign', '--force', '--sign', '-', '--identifier', id, '--entitlements', join(root, entitlements), join(app, 'Contents/MacOS', file)])
}

export const packagerConfig = () => Bun.TOML.parse(readFileSync(join(root, 'packaging/Packager.toml'), 'utf8')) as any

if (import.meta.main) {
  // Les chemins de Packager.toml partent de son dossier ; `tools/voice.sh` a déjà signé les programmes.
  const { exitCode } = Bun.spawnSync(['cargo', 'packager', '--config', JSON.stringify(withHelpers(packagerConfig())), '--formats', 'app,dmg'],
    { cwd: join(root, 'packaging'), stdin: 'ignore', stdout: 'inherit', stderr: 'inherit' })
  process.exit(exitCode)
}
