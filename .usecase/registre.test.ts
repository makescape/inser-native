import { afterEach, expect, test } from 'bun:test'
import { mkdirSync, mkdtempSync, readFileSync, rmSync, symlinkSync, writeFileSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { join } from 'node:path'
import { inventorier, ouvrir, verifier } from './registre'
import { discover } from '../e2e/run'

const plan = inventorier()
const candidat = 'a'.repeat(64)
const temp: string[] = []
function provisoire() {
  const dir = mkdtempSync(join(tmpdir(), 'inser-registre-test-'))
  temp.push(dir)
  return dir
}
afterEach(() => {
  for (const dir of temp.splice(0)) rmSync(dir, { recursive: true, force: true })
})

function exemple() {
  const base = provisoire()
  const extrait = { ...plan, cas: plan.cas.slice(0, 2) }
  const fichier = ouvrir(extrait, base, 'r1', candidat)
  const data = JSON.parse(readFileSync(fichier, 'utf8'))
  const sauver = () => writeFileSync(fichier, JSON.stringify(data))
  const bilan = () => verifier(extrait, base, 'r1', candidat)
  const trace = join(base, 'r1/preuves/essai.md')
  const ids = extrait.cas.map(c => c.id + '@' + c.cible)
  return { base, extrait, fichier, data, sauver, bilan, trace, ids }
}

test('la source du lanceur, les 48 US et les dix sous-tickets mobiles sont couverts', () => {
  expect(plan.cas.filter(c => c.id.startsWith('E2E-'))).toHaveLength(discover().length)
  expect(plan.cas.filter(c => c.id.startsWith('AC-'))).toHaveLength(144)
  expect(plan.cas.filter(c => c.id.startsWith('SC-'))).toHaveLength(48)
  const mobile = plan.cas.filter(c => c.source === '.usecase/mobile.md')
  expect(mobile).toHaveLength(108)
  expect(new Set(mobile.map(c => c.ticket)).size).toBe(10)
  expect(mobile.filter(c => c.id === 'MOB-03.1').map(c => c.cible)).toEqual(['iPhone', 'iPad'])
  expect(mobile.filter(c => c.id === 'MOB-04.1').every(c => c.cible.startsWith('Android-'))).toBe(true)
  expect(plan.cas.length).toBeGreaterThanOrEqual(457)
  expect(inventorier().empreinte).toBe(plan.empreinte)
})

test('une campagne neuve reste intégralement à jouer', () => {
  const base = provisoire()
  ouvrir(plan, base, 'avant', candidat)
  const lecture = verifier(plan, base, 'avant', candidat)
  expect(lecture.total.a_jouer).toBe(plan.cas.length)
  expect(lecture.complet).toBe(false)
})

test('le répertoire de campagne est créé une seule fois et ne sort pas de la racine', () => {
  const { base, fichier, extrait } = exemple()
  const avant = readFileSync(fichier, 'utf8')
  expect(() => ouvrir(extrait, base, 'r1', candidat)).toThrow()
  expect(() => ouvrir(extrait, base, '../r2', candidat)).toThrow('Identifiant')
  expect(() => ouvrir(extrait, base, 'r2', 'inconnu')).toThrow('SHA-256')
  expect(readFileSync(fichier, 'utf8')).toBe(avant)
})

test('une racine redirigée ne reçoit aucun registre', () => {
  const base = provisoire()
  const autre = join(base, 'autre')
  mkdirSync(autre)
  symlinkSync(autre, join(base, 'lien'), 'dir')
  expect(() => ouvrir(plan, join(base, 'lien'), 'r1', candidat)).toThrow('sans lien')
})

test('une autre candidate ou une modification du plan impose une campagne distincte', () => {
  const { base, extrait } = exemple()
  expect(() => verifier(extrait, base, 'r1', 'b'.repeat(64))).toThrow('Candidate')
  expect(() => verifier({ ...extrait, empreinte: 'changement' }, base, 'r1', candidat)).toThrow('Sources')
})

test('un fichier tronqué, une liste vide, un doublon ou un attendu altéré sont refusés', () => {
  const { fichier, data, sauver, bilan } = exemple()
  writeFileSync(fichier, '{')
  expect(bilan).toThrow()
  const [un, deux] = data.cas
  data.cas = []
  sauver()
  expect(bilan).toThrow('Nombre')
  data.cas = [un, un]
  sauver()
  expect(bilan).toThrow('double')
  data.cas = [un, { ...deux, attendu: 'simplifié' }]
  sauver()
  expect(bilan).toThrow('modifié')
})

test('aucun succès sans observation, fichier réel et preuve de la bonne cible', () => {
  const { data, sauver, bilan, trace, ids } = exemple()
  const ligne = data.cas[0]
  ligne.etat = 'reussi'
  sauver()
  expect(bilan).toThrow('Observation')
  ligne.observation = 'Test du registre uniquement'
  ligne.preuve = '../ailleurs.md'
  sauver()
  expect(bilan).toThrow('preuve')
  ligne.preuve = 'essai.md'
  sauver()
  expect(bilan).toThrow()
  writeFileSync(trace, '')
  expect(bilan).toThrow('incorrect')
  writeFileSync(trace, candidat + '\n' + ids[1])
  expect(bilan).toThrow('Référence')
  writeFileSync(trace, 'b'.repeat(64) + '\n' + ids[0])
  expect(bilan).toThrow('candidate')
})

test('une preuve par lien symbolique est refusée', () => {
  const { base, data, sauver, bilan, trace, ids } = exemple()
  const source = join(base, 'piece.md')
  writeFileSync(source, candidat + '\n' + ids[0])
  symlinkSync(source, trace)
  Object.assign(data.cas[0], { etat: 'reussi', observation: 'Essai', preuve: 'essai.md' })
  sauver()
  expect(bilan).toThrow('Fichier de preuve')
})

test('les blocages et les échecs restent visibles, un état inconnu est refusé', () => {
  const { data, sauver, bilan } = exemple()
  Object.assign(data.cas[0], { etat: 'bloque', observation: 'Cible absente' })
  Object.assign(data.cas[1], { etat: 'echec', observation: 'Résultat inattendu' })
  sauver()
  expect(bilan().total).toEqual({ a_jouer: 0, reussi: 0, bloque: 1, echec: 1 })
  expect(bilan().complet).toBe(false)
  data.cas[1].etat = 'ignoré'
  sauver()
  expect(bilan).toThrow('Résultat')
})

test('une preuve synthétique peut documenter deux lignes distinctes du même extrait', () => {
  const { data, sauver, bilan, trace, ids } = exemple()
  writeFileSync(trace, [candidat, ...ids].join('\n'))
  for (const ligne of data.cas) Object.assign(ligne, { etat: 'reussi', observation: 'Essai du valideur', preuve: 'essai.md' })
  data.cas.reverse()
  sauver()
  expect(bilan().complet).toBe(true)
  expect(bilan().total.reussi).toBe(2)
})
