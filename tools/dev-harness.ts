// Le paquet reste dans target, indépendant des nettoyages du dépôt voisin.
import { lstatSync, mkdirSync, mkdtempSync, renameSync, symlinkSync, unlinkSync } from 'node:fs'
import { join, resolve } from 'node:path'

const root = resolve(import.meta.dir, '..')
const target = resolve(root, process.env.CARGO_TARGET_DIR || 'target')
const link = join(target, 'debug', 'orcharness-dev')
const current = lstatSync(link, { throwIfNoEntry: false })
if (current && !current.isSymbolicLink()) throw new Error(`Chemin déjà occupé : ${link}`)
if (process.argv[2] === '--off') {
  if (current) unlinkSync(link)
  process.exit(0)
}

function run(cmd: string[]): string {
  const env = { ...process.env }
  delete env.CARGO_TARGET_DIR
  const result = Bun.spawnSync(cmd, { cwd: resolve(root, '../orcharness'), env, stdout: 'pipe', stderr: 'inherit' })
  if (result.exitCode !== 0) {
    process.stderr.write(result.stdout)
    throw new Error(`Échec de ${cmd.join(' ')}`)
  }
  return result.stdout.toString().trim()
}

run(['bun', 'run', '--cwd', 'kernel/claude-sdk', 'build'])
mkdirSync(join(target, 'debug'), { recursive: true })
// Même un second build du même commit doit laisser le paquet actif intact.
const out = mkdtempSync(join(target, 'orcharness-'))
const dir = run(['bun', 'scripts-package.ts', '--out', out])
if (!dir.startsWith(out + '/') || !lstatSync(join(dir, 'harness.json')).isFile()) {
  throw new Error(`Paquet Orcharness introuvable dans ${out}`)
}
const tmp = join(out, 'selection')
symlinkSync(dir, tmp)
renameSync(tmp, link)
console.log(dir)
