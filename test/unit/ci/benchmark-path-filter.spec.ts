import { expect } from 'chai'
import fs from 'node:fs'
import path from 'node:path'
import { load } from 'js-yaml'

type Step = {
  id?: string
  name?: string
  run?: string
  uses?: string
  with?: Record<string, string>
  env?: Record<string, string>
}

type Job = {
  name?: string
  if?: string
  needs?: string[]
  outputs?: Record<string, string>
  services?: Record<string, { image?: string; env?: Record<string, string>; ports?: string[] }>
  steps?: Step[]
}

type Workflow = {
  jobs: Record<string, Job>
}

const projectRoot = path.resolve(__dirname, '../../..')
const workflow = load(
  fs.readFileSync(path.join(projectRoot, '.github', 'workflows', 'checks.yml'), 'utf8'),
) as Workflow

const filterStep = (workflow.jobs.changes?.steps ?? []).find((step) => step.id === 'filter')
const filters = load(filterStep?.with?.filters ?? '') as Record<string, string[]>
const baselineJob = workflow.jobs['ts-pg-baseline']
const baselineSteps = baselineJob?.steps ?? []

const matchesFilter = (group: string, file: string): boolean =>
  (filters[group] ?? []).some((pattern) => path.matchesGlob(file, pattern))

describe('checks.yml benchmark path filter', () => {
  it('matches both benchmark files from the src filter', () => {
    expect(
      matchesFilter('src', 'scripts/ts-pg-bench.ts'),
      'scripts/ts-pg-bench.ts must run the TypeScript pipeline',
    ).to.equal(true)
    expect(
      matchesFilter('src', 'docs/rewrite/benchmarks/lmdb-50k-seed7.json'),
      'the LMDB artifact must run the TypeScript pipeline',
    ).to.equal(true)
    expect(matchesFilter('src', 'test/unit/scripts/ts-pg-bench.spec.ts')).to.equal(true)
    expect(matchesFilter('src', 'src/scripts/bench-gate.ts')).to.equal(true)
  })

  it('leaves rust and rust-coverage untouched for the benchmark files', () => {
    for (const group of ['rust', 'rust-coverage']) {
      expect(matchesFilter(group, 'scripts/ts-pg-bench.ts'), group).to.equal(false)
      expect(matchesFilter(group, 'docs/rewrite/benchmarks/lmdb-50k-seed7.json'), group).to.equal(
        false,
      )
    }
  })

  it('gates the four required TypeScript jobs on src', () => {
    for (const id of ['lint', 'build-check', 'test-units-and-cover', 'test-integrations-and-cover']) {
      expect(workflow.jobs[id]?.if ?? '', id).to.include("needs.changes.outputs.src == 'true'")
    }
  })
})

describe('checks.yml ts-pg-baseline job', () => {
  const harnessStep = baselineSteps.find((step) =>
    (step.run ?? '').includes('node -r ts-node/register scripts/ts-pg-bench.ts'),
  )

  it('runs only on workflow_dispatch with the disposable Postgres service', () => {
    expect(baselineJob, 'checks.yml must define the ts-pg-baseline job').to.exist
    expect(baselineJob?.if).to.equal("github.event_name == 'workflow_dispatch'")
    expect(baselineJob?.services?.postgres?.image).to.equal('postgres:16-alpine')
    expect(baselineJob?.services?.postgres?.env?.POSTGRES_DB).to.equal('postgres')
  })

  it('lets the harness own the scratch migration through PARITY_ADMIN_URL', () => {
    expect(
      baselineSteps.find((step) => step.name === 'Migrate baseline database'),
      'no separate migrate step',
    ).to.be.undefined
    expect(
      baselineSteps.find((step) => (step.run ?? '').includes('db:migrate')),
      'the harness migrates the scratch database',
    ).to.be.undefined
    expect(harnessStep, 'the job must run the harness').to.exist
    expect(harnessStep?.env?.PARITY_ADMIN_URL).to.equal(
      'postgres://postgres:postgres@localhost:5432/postgres',
    )
    expect(harnessStep?.env).to.not.have.property('DATABASE_URI')
    expect(harnessStep?.env).to.not.have.property('DB_URI')
  })

  it('keeps the baseline checkout, Node pin, artifact parity assertion and upload', () => {
    const baselineCheckout = baselineSteps.find(
      (step) => step.uses?.startsWith('actions/checkout@') && step.with?.path === 'baseline',
    )
    expect(baselineCheckout?.with?.ref).to.equal('main')
    const nodeSetup = baselineSteps.find((step) => step.uses?.startsWith('actions/setup-node@'))
    expect(nodeSetup?.with?.['node-version']).to.equal('24.14.1')
    const verifyStep = baselineSteps.find(
      (step) => step.name === 'Verify artifact against the LMDB workload',
    )
    expect(verifyStep?.run ?? '').to.include("assert.deepStrictEqual(ts.shapes, lmdb.shapes, 'shapes')")
    const uploadStep = baselineSteps.find((step) =>
      step.uses?.startsWith('actions/upload-artifact@'),
    )
    expect(uploadStep?.with?.name).to.equal('ts-pg-50k-seed7')
  })
})
