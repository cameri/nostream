import { expect } from 'chai'
import { spawnSync } from 'child_process'
import fs from 'fs'
import os from 'os'
import path from 'path'

const projectRoot = path.resolve(__dirname, '../../..')
const gatePath = path.join(projectRoot, 'src/scripts/bench-gate.ts')
const committedArtifact = 'docs/rewrite/benchmarks/lmdb-50k-seed7.json'

type Artifact = Record<string, any>
type Band = { median: number; p10: number; p90: number }
type Mutation = (artifact: Artifact) => void

const SHAPE_NAMES = ['create_many', 'create', 'by_id', 'author_kind', 'kind_since', 'tag', 'count']

/** The committed artifact's `workload`, minus `repeats`, which differs by backend. */
const WORKLOAD = {
  concurrency: 1,
  corpus: {
    authors: 200,
    content_len: 256,
    created_at_anchor_unix: 1_700_000_000,
    created_at_window_secs: 2_592_000,
    kind_cycle: [1, 1, 1, 1, 1, 1, 1, 1, 7, 7],
    tag_value_count: 20,
  },
  reads: {
    by_id_offset: 13,
    by_id_stride: 7919,
    counts: 50,
    iterations: 200,
    limits: { author_kind: 100, by_id: 1, kind_since: 500, tag: 100 },
  },
  writes: { create_many_batch: 500, ingest_events: 1000 },
}

const point = (value: number): Band => ({ median: value, p10: value, p90: value })

const metricBands = (p95Us: number, perSecond: number): Record<string, Band> => ({
  p50_us: point(p95Us),
  p95_us: point(p95Us),
  p99_us: point(p95Us),
  per_second: point(perSecond),
  rows_per_second: point(perSecond),
})

/**
 * One base schema-2 artifact. LMDB's numbers are the pass fixture's: it is inside the 1.5x
 * margin on all four REQ shapes (`tag`'s 150 against 100 is the inclusive boundary) and at 1.2x
 * on ingest, while `count` and `create_many` sit far outside it to prove they are not gated.
 */
const baseArtifact = (backend: 'lmdb' | 'postgres'): Artifact => {
  const lmdb = backend === 'lmdb'

  return {
    schema: 2,
    backend,
    seed: 7,
    events: 1_000_000,
    event_count_read_back: 1_000_000,
    workload: { ...JSON.parse(JSON.stringify(WORKLOAD)), repeats: lmdb ? 3 : 1 },
    shapes: SHAPE_NAMES.map((shape) => ({ shape, count: 1, rows: 1 })),
    volatile: {
      machine: { cpu_model: 'bench-host', os: 'linux', arch: 'x86_64', profile: 'release' },
      repeats: {
        create_many: metricBands(lmdb ? 30_000 : 1_000, lmdb ? 1 : 1_000),
        create: metricBands(lmdb ? 4_655 : 100, lmdb ? 120 : 100),
        by_id: metricBands(lmdb ? 60 : 100, 37_615),
        author_kind: metricBands(lmdb ? 120 : 100, 37_615),
        kind_since: metricBands(lmdb ? 140 : 100, 37_615),
        tag: metricBands(lmdb ? 150 : 100, 37_615),
        count: metricBands(lmdb ? 10_000 : 100, 1),
        read_back: metricBands(lmdb ? 20_434 : 100, 1),
      },
      store: lmdb ? { data_bytes: 1, bytes_per_event: 1 } : { data_bytes: null, bytes_per_event: null },
      timings: {},
    },
  }
}

const at = (artifact: Artifact, dotted: string): Artifact =>
  dotted.split('.').reduce((node, key) => node[key], artifact)

const set = (artifact: Artifact, dotted: string, value: unknown): void => {
  const keys = dotted.split('.')
  const leaf = keys.pop() as string
  const parent = keys.length === 0 ? artifact : at(artifact, keys.join('.'))
  parent[leaf] = value
}

const remove = (artifact: Artifact, dotted: string): void => {
  const keys = dotted.split('.')
  const leaf = keys.pop() as string
  const parent = keys.length === 0 ? artifact : at(artifact, keys.join('.'))
  delete parent[leaf]
}

const write = (directory: string, name: string, content: Artifact | string): string => {
  const file = path.join(directory, name)
  fs.writeFileSync(file, typeof content === 'string' ? content : JSON.stringify(content, null, 2))
  return file
}

const writePair = (
  directory: string,
  name: string,
  mutateLmdb: Mutation = () => {},
  mutatePostgres: Mutation = () => {},
): { lmdb: string; postgres: string } => {
  const lmdb = baseArtifact('lmdb')
  const postgres = baseArtifact('postgres')
  mutateLmdb(lmdb)
  mutatePostgres(postgres)

  return {
    lmdb: write(directory, `${name}-lmdb.json`, lmdb),
    postgres: write(directory, `${name}-postgres.json`, postgres),
  }
}

type GateRun = { status: number | null; stdout: string; stderr: string }

/** Spawn the gate the way a caller would; the exit code and the printed lines are the contract. */
const runGate = (...args: string[]): GateRun => {
  const result = spawnSync(process.execPath, ['-r', 'ts-node/register', gatePath, ...args], {
    cwd: projectRoot,
    encoding: 'utf-8',
    timeout: 30_000,
  })

  return { status: result.status, stdout: result.stdout ?? '', stderr: result.stderr ?? '' }
}

const expectRefusal = (run: GateRun, detail: string): void => {
  expect(run.stdout).to.equal('')
  expect(run.status, run.stderr).to.equal(2)
  expect(run.stderr).to.equal(`bench-gate: refused: ${detail}\n`)
}

const expectVerdict = (run: GateRun, status: number, lines: string[]): void => {
  expect(run.stdout).to.equal('')
  expect(run.status, run.stderr).to.equal(status)
  expect(run.stderr).to.equal(`${lines.join('\n')}\n`)
}

const replaceLine = (lines: string[], prefix: string, replacement: string): string[] =>
  lines.map((line) => (line.startsWith(prefix) ? replacement : line))

const PASS_LINES = [
  'hosts: lmdb bench-host (linux x86_64, profile release); postgres bench-host (linux x86_64, profile release)',
  'req by_id: lmdb p95 median 60 us (band 60..60); postgres p95 median 100 us (band 100..100); within 1.5x',
  'req author_kind: lmdb p95 median 120 us (band 120..120); postgres p95 median 100 us (band 100..100); within 1.5x',
  'req kind_since: lmdb p95 median 140 us (band 140..140); postgres p95 median 100 us (band 100..100); within 1.5x',
  'req tag: lmdb p95 median 150 us (band 150..150); postgres p95 median 100 us (band 100..100); within 1.5x',
  'ingest create: lmdb 120 ops/s (band 120..120); postgres 100 ops/s (band 100..100); at or above 1.0x',
  'bench-gate: PASS',
]

describe('bench-gate (src/scripts/bench-gate.ts)', function () {
  this.timeout(30_000)

  let directory: string

  before(function () {
    directory = fs.mkdtempSync(path.join(os.tmpdir(), 'bench-gate-'))
  })

  after(function () {
    fs.rmSync(directory, { recursive: true, force: true })
  })

  it('refuses zero arguments', () => {
    expectRefusal(runGate(), 'expected exactly two artifact paths, got 0')
  })

  it('refuses one argument', () => {
    expectRefusal(runGate(path.join(directory, 'args-1.json')), 'expected exactly two artifact paths, got 1')
  })

  it('refuses three arguments', () => {
    const first = path.join(directory, 'args-3-a.json')
    const second = path.join(directory, 'args-3-b.json')
    const third = path.join(directory, 'args-3-c.json')

    expectRefusal(runGate(first, second, third), 'expected exactly two artifact paths, got 3')
  })

  it('refuses a baseline path it cannot read', () => {
    const pair = writePair(directory, 'missing-baseline')
    const missing = path.join(directory, 'missing-baseline-absent.json')

    expectRefusal(runGate(pair.lmdb, missing), `cannot read ${missing}`)
  })

  it('refuses an artifact that is not JSON', () => {
    const pair = writePair(directory, 'unparseable')
    const broken = write(directory, 'unparseable-postgres.json', '{')

    expectRefusal(runGate(pair.lmdb, broken), `cannot parse ${broken} as JSON`)
  })

  it('refuses an artifact whose schema is not 2', () => {
    const pair = writePair(
      directory,
      'schema',
      () => {},
      (postgres) => set(postgres, 'schema', 3),
    )

    expectRefusal(runGate(pair.lmdb, pair.postgres), `${pair.postgres}: schema 3 is not supported (this gate reads schema 2)`)
  })

  it('refuses a missing band', () => {
    const pair = writePair(
      directory,
      'metric-missing',
      () => {},
      (postgres) => remove(postgres, 'volatile.repeats.tag.p95_us'),
    )

    expectRefusal(runGate(pair.lmdb, pair.postgres), `${pair.postgres}: volatile.repeats.tag.p95_us is missing`)
  })

  it('refuses a band field that is not an integer', () => {
    const pair = writePair(
      directory,
      'metric-string',
      () => {},
      (postgres) => set(postgres, 'volatile.repeats.tag.p95_us.median', '120'),
    )

    expectRefusal(
      runGate(pair.lmdb, pair.postgres),
      `${pair.postgres}: volatile.repeats.tag.p95_us.median is not a non-negative integer`,
    )
  })

  it('refuses a band not ordered p10 <= median <= p90', () => {
    const pair = writePair(
      directory,
      'band-inverted',
      () => {},
      (postgres) => set(postgres, 'volatile.repeats.tag.p95_us', { median: 120, p10: 130, p90: 140 }),
    )

    expectRefusal(
      runGate(pair.lmdb, pair.postgres),
      `${pair.postgres}: volatile.repeats.tag.p95_us is not ordered p10 <= median <= p90`,
    )
  })

  it('refuses a corpus the rule does not cover', () => {
    const pair = writePair(
      directory,
      'corpus-50000',
      (lmdb) => set(lmdb, 'events', 50_000),
      (postgres) => set(postgres, 'events', 50_000),
    )

    expectRefusal(
      runGate(pair.lmdb, pair.postgres),
      `${pair.lmdb}: events 50000 is not a corpus the rule covers (covered: 1000000, 10000000)`,
    )
  })

  it('refuses two artifacts at different corpora', () => {
    const pair = writePair(
      directory,
      'corpus-mismatch',
      () => {},
      (postgres) => set(postgres, 'events', 10_000_000),
    )

    expectRefusal(runGate(pair.lmdb, pair.postgres), 'artifacts name different corpora: 1000000 and 10000000')
  })

  it('refuses two artifacts at different seeds', () => {
    const pair = writePair(
      directory,
      'seed',
      () => {},
      (postgres) => set(postgres, 'seed', 8),
    )

    expectRefusal(runGate(pair.lmdb, pair.postgres), 'artifacts name different seeds: 7 and 8')
  })

  it('refuses two artifacts of one backend', () => {
    const pair = writePair(
      directory,
      'backend-same',
      () => {},
      (postgres) => set(postgres, 'backend', 'lmdb'),
    )

    expectRefusal(runGate(pair.lmdb, pair.postgres), 'expected one lmdb and one postgres artifact, got lmdb and lmdb')
  })

  it('refuses an unknown backend', () => {
    const pair = writePair(
      directory,
      'backend-unknown',
      () => {},
      (postgres) => set(postgres, 'backend', 'sqlite'),
    )

    expectRefusal(runGate(pair.lmdb, pair.postgres), 'expected one lmdb and one postgres artifact, got lmdb and sqlite')
  })

  it('refuses a workload that differs', () => {
    const pair = writePair(
      directory,
      'workload',
      () => {},
      (postgres) => set(postgres, 'workload.reads.limits.tag', 50),
    )

    expectRefusal(runGate(pair.lmdb, pair.postgres), 'workload.reads.limits.tag differs: 100 and 50')
  })

  it('refuses a profile difference', () => {
    const pair = writePair(
      directory,
      'profile',
      () => {},
      (postgres) => set(postgres, 'volatile.machine.profile', 'debug'),
    )

    expectRefusal(runGate(pair.lmdb, pair.postgres), 'volatile.machine.profile differs: "release" and "debug"')
  })

  it('refuses a shape present in one artifact only', () => {
    const pair = writePair(
      directory,
      'shape-missing',
      () => {},
      (postgres) => {
        postgres.shapes = (postgres.shapes as Artifact[]).filter((row) => row.shape !== 'count')
      },
    )

    expectRefusal(runGate(pair.lmdb, pair.postgres), `${pair.postgres}: shape count is missing`)
  })

  it('refuses an LMDB artifact whose read-back count is short of its corpus', () => {
    const pair = writePair(
      directory,
      'incomplete-readback-lmdb',
      (lmdb) => set(lmdb, 'event_count_read_back', 999_000),
    )

    expectRefusal(
      runGate(pair.lmdb, pair.postgres),
      `${pair.lmdb}: event_count_read_back 999000 does not match events 1000000`,
    )
  })

  it('refuses a Postgres artifact whose read-back count is short of its corpus', () => {
    const pair = writePair(
      directory,
      'incomplete-readback-postgres',
      () => {},
      (postgres) => set(postgres, 'event_count_read_back', 999_000),
    )

    expectRefusal(
      runGate(pair.lmdb, pair.postgres),
      `${pair.postgres}: event_count_read_back 999000 does not match events 1000000`,
    )
  })

  it('refuses an artifact whose REQ shape returned zero rows', () => {
    const pair = writePair(
      directory,
      'empty-reads-shape',
      (lmdb) => {
        const row = (lmdb.shapes as Artifact[]).find((shape) => shape.shape === 'tag') as Artifact
        row.rows = 0
      },
    )

    expectRefusal(runGate(pair.lmdb, pair.postgres), `${pair.lmdb}: shape tag returned 0 rows`)
  })

  it('refuses an artifact whose ingest shape returned zero rows', () => {
    const pair = writePair(
      directory,
      'empty-reads-ingest',
      () => {},
      (postgres) => {
        const row = (postgres.shapes as Artifact[]).find((shape) => shape.shape === 'create') as Artifact
        row.rows = 0
      },
    )

    expectRefusal(runGate(pair.lmdb, pair.postgres), `${pair.postgres}: shape create returned 0 rows`)
  })

  it('passes when cpu_model is null on both hosts', () => {
    const pair = writePair(
      directory,
      'cpu-model-null',
      (lmdb) => set(lmdb, 'volatile.machine.cpu_model', null),
      (postgres) => set(postgres, 'volatile.machine.cpu_model', null),
    )

    const expected = replaceLine(
      PASS_LINES,
      'hosts:',
      'hosts: lmdb unknown (linux x86_64, profile release); postgres unknown (linux x86_64, profile release)',
    )

    expectVerdict(runGate(pair.lmdb, pair.postgres), 0, expected)
  })

  it('passes a comparable pair, reading the roles from backend', () => {
    const pair = writePair(directory, 'pass')

    expectVerdict(runGate(pair.postgres, pair.lmdb), 0, PASS_LINES)
  })

  it('passes when a non-gated band differs wildly', () => {
    const pair = writePair(
      directory,
      'pass-ignores-count',
      (lmdb) => set(lmdb, 'volatile.repeats.read_back.p95_us', { median: 500_000, p10: 1, p90: 999_999 }),
      (postgres) => set(postgres, 'volatile.repeats.read_back.p95_us', point(1)),
    )

    const run = runGate(pair.lmdb, pair.postgres)

    expectVerdict(run, 0, PASS_LINES)
    expect(run.stderr).to.not.match(/count|create_many|read_back/)
  })

  it('fails a p95 outside the margin on one shape', () => {
    const pair = writePair(
      directory,
      'p95-fail',
      (lmdb) => {
        set(lmdb, 'volatile.repeats.tag.p95_us', point(151))
        set(lmdb, 'volatile.repeats.count.p95_us', point(100))
      },
    )

    const expected = replaceLine(
      replaceLine(
        PASS_LINES,
        'req tag:',
        'req tag: lmdb p95 median 151 us (band 151..151); postgres p95 median 100 us (band 100..100); outside 1.5x',
      ),
      'bench-gate:',
      'bench-gate: FAIL',
    )

    expectVerdict(runGate(pair.lmdb, pair.postgres), 1, expected)
  })

  it('fails a slow ingest even when the bulk load is fast', () => {
    const pair = writePair(
      directory,
      'ingest-fail',
      (lmdb) => {
        set(lmdb, 'volatile.repeats.create.per_second', point(99))
        set(lmdb, 'volatile.repeats.create_many.per_second', point(500))
      },
    )

    const expected = replaceLine(
      replaceLine(
        PASS_LINES,
        'ingest create:',
        'ingest create: lmdb 99 ops/s (band 99..99); postgres 100 ops/s (band 100..100); below 1.0x',
      ),
      'bench-gate:',
      'bench-gate: FAIL',
    )

    expectVerdict(runGate(pair.lmdb, pair.postgres), 1, expected)
  })

  it('passes an ingest exactly at the floor', () => {
    const pair = writePair(
      directory,
      'ingest-equal',
      (lmdb) => set(lmdb, 'volatile.repeats.create.per_second', point(100)),
    )

    const expected = replaceLine(
      PASS_LINES,
      'ingest create:',
      'ingest create: lmdb 100 ops/s (band 100..100); postgres 100 ops/s (band 100..100); at or above 1.0x',
    )

    expectVerdict(runGate(pair.lmdb, pair.postgres), 0, expected)
  })

  it('fails a straddle on the REQ edge', () => {
    const pair = writePair(
      directory,
      'straddle',
      (lmdb) => set(lmdb, 'volatile.repeats.by_id.p95_us', { median: 120, p10: 100, p90: 160 }),
    )

    const expected = replaceLine(
      replaceLine(
        PASS_LINES,
        'req by_id:',
        'req by_id: lmdb p95 median 120 us (band 100..160); postgres p95 median 100 us (band 100..100); straddle 1.5x',
      ),
      'bench-gate:',
      'bench-gate: FAIL',
    )

    expectVerdict(runGate(pair.lmdb, pair.postgres), 1, expected)
  })

  it('fails a straddle at ten repeats', () => {
    const pair = writePair(
      directory,
      'straddle-10',
      (lmdb) => {
        set(lmdb, 'volatile.repeats.by_id.p95_us', { median: 120, p10: 100, p90: 160 })
        set(lmdb, 'workload.repeats', 10)
      },
      (postgres) => set(postgres, 'workload.repeats', 10),
    )

    const expected = replaceLine(
      replaceLine(
        PASS_LINES,
        'req by_id:',
        'req by_id: lmdb p95 median 120 us (band 100..160); postgres p95 median 100 us (band 100..100); straddle 1.5x',
      ),
      'bench-gate:',
      'bench-gate: FAIL',
    )

    expectVerdict(runGate(pair.lmdb, pair.postgres), 1, expected)
  })

  it('fails a straddle on the ingest edge', () => {
    const pair = writePair(
      directory,
      'ingest-straddle',
      (lmdb) => set(lmdb, 'volatile.repeats.create.per_second', { median: 100, p10: 50, p90: 150 }),
    )

    const expected = replaceLine(
      replaceLine(
        PASS_LINES,
        'ingest create:',
        'ingest create: lmdb 100 ops/s (band 50..150); postgres 100 ops/s (band 100..100); straddle 1.0x',
      ),
      'bench-gate:',
      'bench-gate: FAIL',
    )

    expectVerdict(runGate(pair.lmdb, pair.postgres), 1, expected)
  })

  it('passes a wide Postgres band whose median and edge are inside', () => {
    const pair = writePair(
      directory,
      'pg-band',
      (lmdb) => set(lmdb, 'volatile.repeats.by_id.p95_us', point(120)),
      (postgres) => {
        set(postgres, 'volatile.repeats.by_id.p95_us', { median: 140, p10: 50, p90: 200 })
        set(postgres, 'workload.repeats', 3)
      },
    )

    const expected = replaceLine(
      PASS_LINES,
      'req by_id:',
      'req by_id: lmdb p95 median 120 us (band 120..120); postgres p95 median 140 us (band 50..200); within 1.5x',
    )

    expectVerdict(runGate(pair.lmdb, pair.postgres), 0, expected)
  })

  it('refuses an LMDB artifact below the minimum repeat count', () => {
    const pair = writePair(
      directory,
      'repeat-below-min',
      (lmdb) => {
        set(lmdb, 'workload.repeats', 1)
        set(lmdb, 'volatile.repeats.by_id.p95_us', point(160))
      },
    )

    expectRefusal(runGate(pair.lmdb, pair.postgres), `${pair.lmdb}: workload.repeats 1 is below the minimum of 3`)
  })

  it('reads the committed artifact and refuses its corpus', () => {
    expectRefusal(
      runGate(committedArtifact, committedArtifact),
      `${committedArtifact}: events 50000 is not a corpus the rule covers (covered: 1000000, 10000000)`,
    )
  })
})
