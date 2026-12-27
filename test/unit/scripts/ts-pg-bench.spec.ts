import { expect } from 'chai'
import { spawnSync } from 'node:child_process'
import fs from 'node:fs'
import os from 'node:os'
import path from 'node:path'

import type { Event } from '../../../src/@types/event'
import type { SubscriptionFilter as EventSubscriptionFilter } from '../../../src/@types/subscription'
import { isEventMatchingFilter } from '../../../src/utils/event'
import {
  authorPubkey,
  bandFromValues,
  byIdTarget,
  COUNT_ITERATIONS,
  corpusEvent,
  corpusSpan,
  type CorpusEvent,
  eventId,
  expectedMatches,
  expectedShapeTotals,
  KIND_CYCLE,
  nearestRank,
  ONE_SHOT_DB_TIMEOUT_MS,
  oneShotDbConfig,
  parseArgs,
  READ_ITERATIONS,
  readFilters,
  readLimit,
  requireParityAdminUrl,
  scratchDatabaseUrl,
  shapeBandsFromTimings,
  sinceFor,
  timingFromSamples,
  untilFor,
  verifyReport,
  workload,
  type Report,
  type ShapeName,
} from '../../../scripts/ts-pg-bench'

const lmdb = JSON.parse(
  fs.readFileSync(
    path.resolve(__dirname, '../../../docs/rewrite/benchmarks/lmdb-50k-seed7.json'),
    'utf8',
  ),
)

const projectRoot = path.resolve(__dirname, '../../..')
const harnessPath = path.join(projectRoot, 'scripts/ts-pg-bench.ts')

const bruteForceMatches = (
  corpus: CorpusEvent[],
  name: string,
  iteration: number,
  events: number,
  seed: number,
): number => {
  const filters = readFilters(name, iteration, events, seed)
  return corpus.filter((event) =>
    filters.some((filter) =>
      isEventMatchingFilter(filter as unknown as EventSubscriptionFilter)(
        event as unknown as Event,
      ),
    ),
  ).length
}

const validReport = (): Report => {
  const shapes = lmdb.shapes.map((shape: { shape: ShapeName; count: number; rows: number }) => ({
    name: shape.shape,
    count: shape.count,
    rows: shape.rows,
  }))
  const timing = { ops: 1, p50_us: 1, p95_us: 1, p99_us: 1, per_second: 1, rows_per_second: 1 }
  const band = { median: 1, p10: 1, p90: 1 }
  const bands = {
    per_second: band,
    rows_per_second: band,
    p50_us: band,
    p95_us: band,
    p99_us: band,
  }
  const names = lmdb.shapes.map((shape: { shape: string }) => shape.shape)
  return {
    backend: 'postgres',
    seed: 7,
    events: 50_000,
    repeat_count: 1,
    event_count_read_back: 50_000,
    shapes,
    timings: Object.fromEntries([...names, 'read_back'].map((name) => [name, { ...timing }])),
    bands: Object.fromEntries([...names, 'read_back'].map((name) => [name, { ...bands }])),
    repeat_shapes: [shapes.map((shape) => ({ ...shape }))],
    repeat_read_backs: [50_000],
  }
}

const setShape = (
  report: Report,
  name: string,
  field: 'count' | 'rows',
  value: number,
): void => {
  const shape = report.shapes.find((entry) => entry.name === name)
  if (!shape) {
    throw new Error(`missing shape ${name}`)
  }
  shape[field] = value
}

describe('ts-pg-bench corpus', () => {
  it('cycles authors over 200 and wraps index 200 back to author 0', () => {
    expect(corpusEvent(199, 7).pubkey).to.equal(authorPubkey(199, 7))
    expect(corpusEvent(200, 7).pubkey).to.equal(authorPubkey(0, 7))

    const block = Array.from({ length: 200 }, (_, index) => corpusEvent(index, 7).pubkey)
    expect(new Set(block).size).to.equal(200)
  })

  it('takes kinds from the fixed cycle at the author-plus-block position', () => {
    expect(KIND_CYCLE).to.deep.equal([1, 1, 1, 1, 1, 1, 1, 1, 7, 7])
    expect(corpusEvent(8, 7).kind).to.equal(7)
    expect(corpusEvent(10, 7).kind).to.equal(1)
    expect(corpusEvent(207, 7).kind).to.equal(7)
  })

  it('lays out the event id and author pubkey as little-endian bytes', () => {
    expect(eventId(0, 7)).to.equal(`0000000000000000${'0700000000000000'}${'0'.repeat(32)}`)
    expect(authorPubkey(199, 7)).to.equal(`c700${'0700000000000000'}${'0'.repeat(44)}`)
    expect(Buffer.from(eventId(0x0102, 7), 'hex').subarray(0, 8)).to.deep.equal(
      Buffer.from([2, 1, 0, 0, 0, 0, 0, 0]),
    )
    expect(corpusEvent(3, 7).sig).to.equal('0'.repeat(128))
  })

  it('builds 256-byte content from the index hex and x padding', () => {
    const first = corpusEvent(0, 7)
    expect(first.content).to.have.length(256)
    expect(first.content).to.equal(`${'0'.repeat(64)}${'x'.repeat(192)}`)
    expect(corpusEvent(10, 7).content.slice(0, 64)).to.equal('a'.padStart(64, '0'))
  })

  it('wraps tag values at 20', () => {
    expect(corpusEvent(19, 7).tags).to.deep.equal([['t', 'bench-19']])
    expect(corpusEvent(20, 7).tags).to.deep.equal([['t', 'bench-0']])
  })

  it('derives created_at by subtracting the index modulo the anchor window', () => {
    expect(corpusEvent(0, 7).created_at).to.equal(1_700_000_000)
    expect(corpusEvent(49_999, 7).created_at).to.equal(1_699_950_001)
  })
})

describe('ts-pg-bench read windows', () => {
  it('caps the corpus span at the created-at window', () => {
    expect(corpusSpan(50_000)).to.equal(50_000)
    expect(corpusSpan(200_000)).to.equal(200_000)
    expect(corpusSpan(2_592_000)).to.equal(2_592_000)
    expect(corpusSpan(3_000_000)).to.equal(2_592_000)
  })

  it('moves the since and until windows with integer division', () => {
    expect(sinceFor(0, 50_000)).to.equal(1_699_950_000)
    expect(sinceFor(199, 50_000)).to.equal(1_699_999_750)
    expect(untilFor(0, 50_000)).to.equal(1_700_000_000)
    expect(untilFor(49, 50_000)).to.equal(1_699_951_000)
  })

  it('targets by_id modulo the corpus size and wraps like u64 arithmetic', () => {
    expect(byIdTarget(0, 50_000, 7)).to.equal(5_446)
    expect(byIdTarget(199, 50_000, 7)).to.equal(
      (7 * 7_919 + 199 * 7_919 + 13) % 50_000,
    )
    expect(byIdTarget(0, 50_000, 3_000_000_000_000_000)).to.equal(48_397)
    expect(byIdTarget(0, 50_000, Number.MAX_SAFE_INTEGER)).to.equal(2_894)
  })

  it('builds each read shape filter with its window and limit', () => {
    expect(readFilters('by_id', 0, 50_000, 7)).to.deep.equal([
      { ids: [eventId(5_446, 7)], limit: 1 },
    ])
    expect(readFilters('author_kind', 0, 50_000, 7)).to.deep.equal([
      { authors: [authorPubkey(0, 7)], kinds: [1], limit: 100 },
    ])
    expect(readFilters('author_kind', 199, 50_000, 7)).to.deep.equal([
      { authors: [authorPubkey(199, 7)], kinds: [1], limit: 100 },
    ])
    expect(readFilters('kind_since', 0, 50_000, 7)).to.deep.equal([
      { kinds: [1], since: 1_699_950_000, limit: 500 },
    ])
    expect(readFilters('kind_since', 199, 50_000, 7)).to.deep.equal([
      { kinds: [1], since: 1_699_999_750, limit: 500 },
    ])
    expect(readFilters('tag', 19, 50_000, 7)).to.deep.equal([
      { '#t': ['bench-19'], limit: 100 },
    ])
    expect(readFilters('tag', 20, 50_000, 7)).to.deep.equal([
      { '#t': ['bench-0'], limit: 100 },
    ])
    expect(readFilters('count', 0, 50_000, 7)).to.deep.equal([
      { kinds: [1], until: 1_700_000_000 },
    ])
    expect(readFilters('count', 49, 50_000, 7)).to.deep.equal([
      { kinds: [1], until: 1_699_951_000 },
    ])
  })

  it('maps limits per shape and leaves count unbounded', () => {
    expect(readLimit('by_id')).to.equal(1)
    expect(readLimit('author_kind')).to.equal(100)
    expect(readLimit('kind_since')).to.equal(500)
    expect(readLimit('tag')).to.equal(100)
    expect(readLimit('count')).to.equal(null)
  })
})

describe('ts-pg-bench percentiles, bands and rates', () => {
  it('uses nearest rank for 200 sorted samples', () => {
    const sorted = Array.from({ length: 200 }, (_, index) => index + 1)
    expect(nearestRank(sorted, 50)).to.equal(100)
    expect(nearestRank(sorted, 95)).to.equal(190)
    expect(nearestRank(sorted, 99)).to.equal(198)
    expect(nearestRank(sorted, 10)).to.equal(20)
    expect(nearestRank([], 50)).to.equal(0)
  })

  it('derives integer rates from the summed call times, not the median', () => {
    const timing = timingFromSamples({ values: [10, 90], rows: 20_100 })
    expect(timing).to.deep.equal({
      ops: 2,
      p50_us: 10,
      p95_us: 90,
      p99_us: 90,
      per_second: Math.floor((2 * 1_000_000) / 100),
      rows_per_second: Math.floor((20_100 * 1_000_000) / 100),
    })

    const zeroTotal = timingFromSamples({ values: [0, 0], rows: 5 })
    expect(zeroTotal.per_second).to.equal(2_000_000)
    expect(zeroTotal.rows_per_second).to.equal(5_000_000)
  })

  it('reduces three samples to the smallest, middle and largest for a band', () => {
    expect(bandFromValues([30, 10, 20])).to.deep.equal({ median: 20, p10: 10, p90: 30 })
    expect(bandFromValues([42])).to.deep.equal({ median: 42, p10: 42, p90: 42 })
  })

  it('carries both rates and every percentile into the repeat bands', () => {
    const timings = [
      { ops: 1, p50_us: 5, p95_us: 10, p99_us: 15, per_second: 100, rows_per_second: 200 },
      { ops: 1, p50_us: 10, p95_us: 20, p99_us: 30, per_second: 200, rows_per_second: 400 },
      { ops: 1, p50_us: 15, p95_us: 30, p99_us: 45, per_second: 300, rows_per_second: 600 },
    ]
    const bands = shapeBandsFromTimings(timings)
    expect(bands.p95_us).to.deep.equal({ median: 20, p10: 10, p90: 30 })
    expect(bands.per_second).to.deep.equal({ median: 200, p10: 100, p90: 300 })
    expect(bands.rows_per_second).to.deep.equal({ median: 400, p10: 200, p90: 600 })
    expect(bands.p99_us).to.deep.equal({ median: 30, p10: 15, p90: 45 })
  })
})

describe('ts-pg-bench disposable target', () => {
  it('derives the scratch URL preserving credentials, host, port and query', () => {
    expect(
      scratchDatabaseUrl('postgres://user:pass@host:5432/postgres?sslmode=require'),
    ).to.equal('postgres://user:pass@host:5432/nostream_bench_ts?sslmode=require')
    expect(
      scratchDatabaseUrl('postgres://user:pass@host:5432/postgres?sslrootcert=/etc/ssl/cert.pem'),
    ).to.equal(
      'postgres://user:pass@host:5432/nostream_bench_ts?sslrootcert=/etc/ssl/cert.pem',
    )
    expect(scratchDatabaseUrl('postgres://user:pass@host:5432/postgres')).to.equal(
      'postgres://user:pass@host:5432/nostream_bench_ts',
    )
    expect(scratchDatabaseUrl('postgres://host:5432')).to.equal(
      'postgres://host:5432/nostream_bench_ts',
    )
  })

  it('refuses an absent or empty PARITY_ADMIN_URL with the exact message', () => {
    const refusal =
      'PARITY_ADMIN_URL must name an administrative database, e.g. postgres://postgres:postgres@host:5432/postgres'
    const attempt = (env: NodeJS.ProcessEnv): string => {
      try {
        return requireParityAdminUrl(env)
      } catch (error) {
        return error instanceof Error ? error.message : String(error)
      }
    }
    expect(attempt({})).to.equal(refusal)
    expect(attempt({ PARITY_ADMIN_URL: '' })).to.equal(refusal)
    expect(attempt({ PARITY_ADMIN_URL: 'postgres://postgres:postgres@host:5432/postgres' })).to.equal(
      'postgres://postgres:postgres@host:5432/postgres',
    )
  })

  it('bounds the one-shot admin and migration clients so an unreachable host cannot hang', () => {
    expect(
      oneShotDbConfig('postgres://postgres:postgres@host:5432/postgres'),
    ).to.deep.equal({
      client: 'pg',
      connection: {
        connectionString: 'postgres://postgres:postgres@host:5432/postgres',
        connectionTimeoutMillis: 3000,
      },
      pool: {
        min: 0,
        max: 1,
        idleTimeoutMillis: 1000,
        acquireTimeoutMillis: 3000,
        propagateCreateError: true,
      },
      acquireConnectionTimeout: 3000,
    })
    expect(ONE_SHOT_DB_TIMEOUT_MS).to.equal(3000)
  })

  it('spawns the CLI refusing before any connection attempt', function () {
    this.timeout(30_000)
    const directory = fs.mkdtempSync(path.join(os.tmpdir(), 'ts-pg-guard-'))
    try {
      const out = path.join(directory, 'artifact.json')
      const env: NodeJS.ProcessEnv = {
        ...process.env,
        DATABASE_URI: 'postgres://postgres:postgres@127.0.0.1:6120/nostream',
        DB_URI: 'postgres://postgres:postgres@127.0.0.1:6120/nostream',
        DB_ACQUIRE_CONNECTION_TIMEOUT: '2000',
      }
      delete env.PARITY_ADMIN_URL
      const result = spawnSync(
        process.execPath,
        ['-r', 'ts-node/register', harnessPath, '--events', '1001', '--out', out],
        { cwd: projectRoot, encoding: 'utf8', env, timeout: 30_000 },
      )
      expect(result.stdout).to.equal('')
      expect(result.status, result.stderr).to.equal(2)
      expect(result.stderr).to.equal(
        'ts-pg-bench: PARITY_ADMIN_URL must name an administrative database, e.g. postgres://postgres:postgres@host:5432/postgres\n',
      )
      expect(fs.existsSync(out)).to.equal(false)
    } finally {
      fs.rmSync(directory, { recursive: true, force: true })
    }
  })
})

describe('ts-pg-bench expected totals', () => {
  it('matches a brute-force corpus scan for every shape at several sizes', () => {
    for (const events of [1001, 2000, 4321]) {
      const corpus = Array.from({ length: events }, (_, index) => corpusEvent(index, 7))
      for (const name of ['by_id', 'author_kind', 'kind_since', 'tag', 'count']) {
        const iterations = name === 'count' ? COUNT_ITERATIONS : READ_ITERATIONS
        const sampled = new Set([
          0,
          1,
          Math.floor(iterations / 2),
          iterations - 2,
          iterations - 1,
        ])
        for (let iteration = 0; iteration < iterations; iteration += 17) {
          sampled.add(iteration)
        }
        for (const iteration of sampled) {
          expect(
            expectedMatches(name, iteration, events),
            `${name} at ${events} events, iteration ${iteration}`,
          ).to.equal(bruteForceMatches(corpus, name, iteration, events, 7))
        }
      }
    }
  })

  it('matches the committed 50,000-event totals and the smaller reference corpora', () => {
    const totals = expectedShapeTotals(50_000)
    expect(totals).to.deep.equal({
      by_id: { count: 200, rows: 200 },
      author_kind: { count: 200, rows: 20_000 },
      kind_since: { count: 200, rows: 99_602 },
      tag: { count: 200, rows: 20_000 },
      count: { count: 50, rows: 1_020_000 },
    })
    for (const shape of lmdb.shapes) {
      if (shape.shape in totals) {
        expect(totals[shape.shape as keyof typeof totals]).to.deep.equal({
          count: shape.count,
          rows: shape.rows,
        })
      }
    }
    expect(expectedShapeTotals(1001)).to.deep.equal({
      by_id: { count: 200, rows: 200 },
      author_kind: { count: 200, rows: 801 },
      kind_since: { count: 200, rows: 69_286 },
      tag: { count: 200, rows: 10_010 },
      count: { count: 50, rows: 20_450 },
    })
    expect(expectedShapeTotals(2000)).to.deep.equal({
      by_id: { count: 200, rows: 200 },
      author_kind: { count: 200, rows: 1_600 },
      kind_since: { count: 200, rows: 84_686 },
      tag: { count: 200, rows: 20_000 },
      count: { count: 50, rows: 40_800 },
    })
  })
})

describe('ts-pg-bench verification', () => {
  const expectedByShape = [
    ['by_id', 200, 200],
    ['author_kind', 20_000, 200],
    ['kind_since', 99_602, 200],
    ['tag', 20_000, 200],
    ['count', 1_020_000, 50],
  ] as const

  it('accepts a corpus-consistent valid report', () => {
    expect(verifyReport(validReport())).to.deep.equal([])
  })

  for (const [name, rows, count] of expectedByShape) {
    it(`rejects ${name} rows and count that differ from the corpus`, () => {
      for (const delta of [-1, 1]) {
        const wrongRows = validReport()
        setShape(wrongRows, name, 'rows', rows + delta)
        expect(verifyReport(wrongRows)).to.deep.equal([
          `verify failed: shapes[${name}].rows: expected ${rows}, got ${rows + delta}`,
        ])
        const wrongCount = validReport()
        setShape(wrongCount, name, 'count', count + delta)
        expect(verifyReport(wrongCount)).to.deep.equal([
          `verify failed: shapes[${name}].count: expected ${count}, got ${count + delta}`,
        ])
      }
    })
  }

  it('reports by_id rows and count individually', () => {
    const shortRows = validReport()
    setShape(shortRows, 'by_id', 'rows', 199)
    expect(verifyReport(shortRows)).to.deep.equal([
      'verify failed: shapes[by_id].rows: expected 200, got 199',
    ])
    const shortCount = validReport()
    setShape(shortCount, 'by_id', 'count', 199)
    expect(verifyReport(shortCount)).to.deep.equal([
      'verify failed: shapes[by_id].count: expected 200, got 199',
    ])
    const longRows = validReport()
    setShape(longRows, 'by_id', 'rows', 201)
    expect(verifyReport(longRows)).to.deep.equal([
      'verify failed: shapes[by_id].rows: expected 200, got 201',
    ])
  })
})

describe('ts-pg-bench artifact inputs', () => {
  it('echoes the committed workload with repeats 3', () => {
    expect(workload(3)).to.deep.equal(lmdb.workload)
  })

  it('parses the CLI flags, defaults and refusals', () => {
    expect(
      parseArgs(['--events', '50000', '--seed', '7', '--repeats', '3', '--out', '/tmp/out.json']),
    ).to.deep.equal({ events: 50_000, seed: 7, repeats: 3, out: '/tmp/out.json' })
    expect(parseArgs(['--events', '1001', '--out', 'artifact.json'])).to.deep.equal({
      events: 1001,
      seed: 7,
      repeats: 1,
      out: 'artifact.json',
    })
    expect(() => parseArgs([])).to.throw('--events is required')
    expect(() => parseArgs(['--events', '1000', '--out', 'out.json'])).to.throw(
      'below the minimum of 1001',
    )
    expect(() => parseArgs(['--events', '1001', '--repeats', '0', '--out', 'out.json'])).to.throw(
      'at least 1',
    )
    expect(() => parseArgs(['--events', '1001'])).to.throw('--out is required')
    expect(() => parseArgs(['--bogus', '1'])).to.throw('unknown argument "--bogus"')
    expect(() => parseArgs(['--events', 'abc', '--out', 'out.json'])).to.throw(
      'must be an integer',
    )
    expect(() => parseArgs(['--events', '9007199254740993', '--out', 'out.json'])).to.throw(
      'not a safe integer',
    )
    expect(() => parseArgs(['--events'])).to.throw('--events needs a value')
    expect(() => parseArgs(['--events', '1001', '--seed', '-1', '--out', 'out.json'])).to.throw(
      '--seed must be a non-negative integer',
    )
  })
})
