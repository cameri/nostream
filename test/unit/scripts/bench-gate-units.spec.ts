import { expect } from 'chai'

import {
  type Artifact,
  type Band,
  assertRepeatCounts,
  assertRunCompleted,
  bandOf,
  findWorkloadDifference,
  ingestVerdict,
  parseGateArgs,
  reqVerdict,
  resolveRoles,
} from '../../../src/scripts/bench-gate'

/**
 * The gate's pure functions, exercised in process. The spawn cases in
 * `bench-gate.spec.ts` are the contract for exit status and exact stderr; these
 * pin the arithmetic and the refusals they build on, which a spawn cannot show
 * one branch at a time.
 */

const artifactOf = (document: Record<string, unknown>): Artifact => ({ path: 'artifact.json', document })

const shapeRows = (overrides: Record<string, unknown> = {}): Array<{ shape: string; rows: unknown }> =>
  ['create_many', 'create', 'by_id', 'author_kind', 'kind_since', 'tag', 'count'].map((shape) => ({
    shape,
    rows: overrides[shape] ?? 1,
  }))

const point = (value: number): Band => ({ median: value, p10: value, p90: value })

const withBand = (shape: string, metric: string, band: unknown): Artifact =>
  artifactOf({ volatile: { repeats: { [shape]: { [metric]: band } } } })

describe('parseGateArgs', () => {
  it('takes two arguments as paths, whatever they start with', () => {
    expect(parseGateArgs(['--lmdb.json', 'postgres.json'])).to.deep.equal(['--lmdb.json', 'postgres.json'])
  })

  it('refuses zero arguments', () => {
    expect(() => parseGateArgs([])).to.throw('expected exactly two artifact paths, got 0')
  })

  it('refuses one argument', () => {
    expect(() => parseGateArgs(['only.json'])).to.throw('expected exactly two artifact paths, got 1')
  })

  it('refuses three arguments', () => {
    expect(() => parseGateArgs(['a.json', 'b.json', 'c.json'])).to.throw(
      'expected exactly two artifact paths, got 3',
    )
  })
})

describe('resolveRoles', () => {
  it('reads the roles from backend, not from argument order', () => {
    const lmdb = artifactOf({ backend: 'lmdb' })
    const postgres = artifactOf({ backend: 'postgres' })
    const roles = resolveRoles(postgres, lmdb)

    expect(roles.lmdb).to.equal(lmdb)
    expect(roles.postgres).to.equal(postgres)
  })

  it('refuses two artifacts of one backend', () => {
    const first = artifactOf({ backend: 'lmdb' })
    const second = artifactOf({ backend: 'lmdb' })

    expect(() => resolveRoles(first, second)).to.throw(
      'expected one lmdb and one postgres artifact, got lmdb and lmdb',
    )
  })

  it('refuses an unknown backend by name', () => {
    const first = artifactOf({ backend: 'lmdb' })
    const second = artifactOf({ backend: 'sqlite' })

    expect(() => resolveRoles(first, second)).to.throw(
      'expected one lmdb and one postgres artifact, got lmdb and sqlite',
    )
  })

  it('names a missing backend as absent rather than undefined', () => {
    const first = artifactOf({ backend: 'lmdb' })
    const second = artifactOf({})

    expect(() => resolveRoles(first, second)).to.throw(
      'expected one lmdb and one postgres artifact, got lmdb and absent',
    )
  })
})

describe('assertRepeatCounts', () => {
  const withRepeats = (repeats: unknown): Artifact => artifactOf({ workload: { repeats } })

  it('accepts three LMDB repeats against one Postgres repeat', () => {
    expect(() => assertRepeatCounts(withRepeats(3), withRepeats(1))).to.not.throw()
  })

  it('refuses a one-repeat LMDB artifact', () => {
    expect(() => assertRepeatCounts(withRepeats(1), withRepeats(1))).to.throw(
      'artifact.json: workload.repeats 1 is below the minimum of 3',
    )
  })

  it('refuses a zero-repeat Postgres artifact', () => {
    expect(() => assertRepeatCounts(withRepeats(3), withRepeats(0))).to.throw(
      'artifact.json: workload.repeats 0 is below the minimum of 1',
    )
  })

  it('refuses an LMDB repeat count that is not an integer', () => {
    expect(() => assertRepeatCounts(withRepeats('3'), withRepeats(1))).to.throw(
      'artifact.json: workload.repeats is not a non-negative integer',
    )
  })

  it('refuses a Postgres repeat count that is missing', () => {
    expect(() => assertRepeatCounts(withRepeats(3), artifactOf({ workload: {} }))).to.throw(
      'artifact.json: workload.repeats is not a non-negative integer',
    )
  })
})

describe('assertRunCompleted', () => {
  const complete = (overrides: Record<string, unknown> = {}): Artifact =>
    artifactOf({
      events: 1_000_000,
      event_count_read_back: 1_000_000,
      shapes: shapeRows(),
      ...overrides,
    })

  it('accepts an artifact whose read-back and gated rows agree with its corpus', () => {
    expect(() => assertRunCompleted(complete())).to.not.throw()
  })

  it('refuses a read-back count short of the corpus', () => {
    expect(() => assertRunCompleted(complete({ event_count_read_back: 999_000 }))).to.throw(
      'artifact.json: event_count_read_back 999000 does not match events 1000000',
    )
  })

  it('refuses a missing read-back count as absent', () => {
    expect(() => assertRunCompleted(complete({ event_count_read_back: undefined }))).to.throw(
      'artifact.json: event_count_read_back absent does not match events 1000000',
    )
  })

  it('refuses a gated REQ shape with zero rows', () => {
    expect(() => assertRunCompleted(complete({ shapes: shapeRows({ tag: 0 }) }))).to.throw(
      'artifact.json: shape tag returned 0 rows',
    )
  })

  it('refuses the ingest shape with zero rows', () => {
    expect(() => assertRunCompleted(complete({ shapes: shapeRows({ create: 0 }) }))).to.throw(
      'artifact.json: shape create returned 0 rows',
    )
  })

  it('refuses a gated shape whose row count is not an integer', () => {
    expect(() => assertRunCompleted(complete({ shapes: shapeRows({ by_id: '200' }) }))).to.throw(
      'artifact.json: shape by_id rows is not a non-negative integer',
    )
  })

  it('refuses a gated shape whose row count is below zero', () => {
    expect(() => assertRunCompleted(complete({ shapes: shapeRows({ tag: -1 }) }))).to.throw(
      'artifact.json: shape tag rows is not a non-negative integer',
    )
  })

  it('does not gate a shape outside the five, such as count', () => {
    expect(() => assertRunCompleted(complete({ shapes: shapeRows({ count: 0 }) }))).to.not.throw()
  })
})

describe('bandOf', () => {
  it('reads a band that is ordered', () => {
    expect(bandOf(withBand('tag', 'p95_us', { median: 120, p10: 100, p90: 160 }), 'tag', 'p95_us')).to.deep.equal({
      median: 120,
      p10: 100,
      p90: 160,
    })
  })

  it('refuses a missing metric', () => {
    expect(() => bandOf(artifactOf({}), 'tag', 'p95_us')).to.throw(
      'artifact.json: volatile.repeats.tag.p95_us is missing',
    )
  })

  it('refuses a field that is not a non-negative integer', () => {
    expect(() => bandOf(withBand('tag', 'p95_us', { median: '120', p10: 100, p90: 160 }), 'tag', 'p95_us')).to.throw(
      'artifact.json: volatile.repeats.tag.p95_us.median is not a non-negative integer',
    )
  })

  it('refuses a band whose p10 is above its median', () => {
    expect(() => bandOf(withBand('tag', 'p95_us', { median: 120, p10: 130, p90: 140 }), 'tag', 'p95_us')).to.throw(
      'artifact.json: volatile.repeats.tag.p95_us is not ordered p10 <= median <= p90',
    )
  })
})

describe('reqVerdict', () => {
  it('is within at exactly 1.5x', () => {
    expect(reqVerdict(point(150), point(100))).to.equal('within 1.5x')
  })

  it('is outside one microsecond above the margin', () => {
    expect(reqVerdict(point(151), point(100))).to.equal('outside 1.5x')
  })

  it('is a straddle when the median holds and p90 does not', () => {
    expect(reqVerdict({ median: 120, p10: 100, p90: 160 }, point(100))).to.equal('straddle 1.5x')
  })

  it('compares the Postgres p90, not its p10', () => {
    expect(reqVerdict(point(120), { median: 140, p10: 50, p90: 200 })).to.equal('within 1.5x')
  })
})

describe('ingestVerdict', () => {
  it('is at or above at exactly the floor', () => {
    expect(ingestVerdict(point(100), point(100))).to.equal('at or above 1.0x')
  })

  it('is below one operation per second under the floor', () => {
    expect(ingestVerdict(point(99), point(100))).to.equal('below 1.0x')
  })

  it('is a straddle when the median holds and p10 does not', () => {
    expect(ingestVerdict({ median: 100, p10: 50, p90: 150 }, point(100))).to.equal('straddle 1.0x')
  })
})

describe('findWorkloadDifference', () => {
  it('returns undefined for equal echoes', () => {
    expect(findWorkloadDifference({ corpus: { authors: 200 } }, { corpus: { authors: 200 } })).to.equal(undefined)
  })

  it('ignores workload.repeats', () => {
    expect(findWorkloadDifference({ repeats: 3, corpus: {} }, { repeats: 1, corpus: {} })).to.equal(undefined)
  })

  it('names the first differing leaf by its dotted path', () => {
    const left = { reads: { limits: { tag: 100 } } }
    const right = { reads: { limits: { tag: 50 } } }

    expect(findWorkloadDifference(left, right)).to.deep.equal({
      path: 'workload.reads.limits.tag',
      left: 100,
      right: 50,
    })
  })

  it('names a differing array by its own path, order significant', () => {
    const left = { corpus: { kind_cycle: [1, 1, 7] } }
    const right = { corpus: { kind_cycle: [1, 7, 1] } }

    expect(findWorkloadDifference(left, right)?.path).to.equal('workload.corpus.kind_cycle')
  })

  it('names a key present on one side only', () => {
    const difference = findWorkloadDifference({ writes: { ingest_events: 1000 } }, { writes: {} })

    expect(difference?.path).to.equal('workload.writes.ingest_events')
    expect(difference?.left).to.equal(1000)
    expect(difference?.right).to.equal(undefined)
  })
})
