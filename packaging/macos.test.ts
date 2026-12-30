// Hors ligne : `make -n` montre les commandes sans en lancer aucune.
import { expect, test } from 'bun:test'
import { join } from 'node:path'
import { packagerConfig, withHelpers } from './macos'

const root = join(import.meta.dir, '..')

/** Les commandes d'une cible, dans l'ordre. */
function commands(target: string) {
  const { MAKEFLAGS, MAKELEVEL, ...env } = process.env
  const { exitCode, stdout, stderr } = Bun.spawnSync(['make', '-n', target], { cwd: root, env })
  if (exitCode !== 0) throw new Error(stderr.toString())
  return stdout.toString().split('\n')
}

test('les programmes de la voix ne s\'ajoutent que sur Mac', () => {
  const config = packagerConfig()
  expect(config.binaries).toEqual([{ path: 'inser', main: true }])
  expect(withHelpers(config).binaries.map((b: { path: string }) => b.path)).toEqual(['inser', 'inser-voice', 'inser-speech'])
  expect(withHelpers(config).icons).toEqual(config.icons)
})

test.skipIf(process.platform === 'win32')('make run, build et package compilent aussi les programmes de la voix', () => {
  const at = (lines: string[], wanted: RegExp) => lines.findIndex(line => wanted.test(line))
  const run = commands('run')
  expect(run).toContain('sh tools/voice.sh')
  expect(at(run, /^sh tools\/voice\.sh$/)).toBeLessThan(at(run, / run -p inser-app/))
  expect(commands('build')).toContain('sh tools/voice.sh --release')
  const made = commands('package')
  expect(made).toContain('sh tools/voice.sh --release')
  expect(at(made, /^sh tools\/voice\.sh --release$/)).toBeLessThan(at(made, /^bun packaging\/macos\.ts$/))
}, 60_000)
