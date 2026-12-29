import fs from 'node:fs'
import os from 'node:os'
import path from 'node:path'

/**
 * The TypeScript/Postgres arm of the 030 workload: the same corpus, seven shapes, read windows
 * and artifact layout `crates/nostream-storage/examples/bench.rs` defines, driven through the
 * baseline `EventRepository` on `main`.
 *
 * This file is copied into the baseline checkout as `scripts/ts-pg-bench.ts` and run from there
 * against a disposable PostgreSQL server:
 *
 *   PARITY_ADMIN_URL=postgres://postgres:postgres@host:5432/postgres \
 *     node -r ts-node/register scripts/ts-pg-bench.ts --events 50000 --seed 7 --repeats 3 \
 *     --out /tmp/ts-pg-50k-seed7.json
 *
 * The harness drops, creates and migrates its scratch database `nostream_bench_ts` through the
 * administrative connection `PARITY_ADMIN_URL`; external `DATABASE_URI`, `DB_URI`, `DB_*` and
 * `READ_REPLICA_ENABLED` settings cannot redirect it to another database. The pure functions are
 * exported so the unit spec can check them without a database; the database entry point only runs
 * when invoked as a script.
 */

/** The corpus holds this many authors (`author = index % AUTHOR_COUNT`). */
export const AUTHOR_COUNT = 200

/** The kind each corpus event takes, in order: `KIND_CYCLE[cyclePosition(index)]`. */
export const KIND_CYCLE = [1, 1, 1, 1, 1, 1, 1, 1, 7, 7]

/** The kind the read shapes filter on, and the majority of the corpus. */
export const TEXT_NOTE = 1

/** The corpus content's length in bytes: 64 hex characters of the index, then `x`. */
export const CONTENT_LEN = 256

/** How many distinct `["t", "bench-<n>"]` values the corpus carries. */
export const TAG_VALUE_COUNT = 20

/** The newest `created_at` any corpus event carries. */
export const CREATED_AT_ANCHOR_UNIX = 1_700_000_000

/** The `created_at` spread the corpus wraps around, and the bound every read window uses. */
export const CREATED_AT_WINDOW_SECS = 2_592_000

/** Events per `createMany` call: corpus loading, not ingest. */
export const WRITE_BATCH = 500

/** The corpus tail ingested one `create` per call. */
export const INGEST_EVENTS = 1_000

/** Iterations of each of the four filter read shapes. */
export const READ_ITERATIONS = 200

/** Iterations of the `count` shape. */
export const COUNT_ITERATIONS = 50

export const BY_ID_LIMIT = 1
export const AUTHOR_KIND_LIMIT = 100
export const KIND_SINCE_LIMIT = 500
export const TAG_LIMIT = 100

export const DEFAULT_SEED = 7
export const DEFAULT_REPEATS = 1
export const ARTIFACT_SCHEMA = 2

/** The scratch database the Postgres arm drops and recreates on every run. */
export const SCRATCH_DATABASE = 'nostream_bench_ts'

/** Bound on each one-shot connection the harness opens to set up and migrate the scratch DB. */
export const ONE_SHOT_DB_TIMEOUT_MS = 3000

/** `by_id` targets event `(seed * 7_919 + i * 7_919 + 13) % events`. */
export const BY_ID_STRIDE = 7_919
export const BY_ID_OFFSET = 13

/** The shapes the artifact records, in the order it records them. */
export const SHAPES = ['create_many', 'create', 'by_id', 'author_kind', 'kind_since', 'tag', 'count'] as const

/** The four REQ read shapes, in the order the workload runs them. */
export const READ_SHAPES = ['by_id', 'author_kind', 'kind_since', 'tag'] as const

/** The shapes the timing maps carry, including the unbounded `read_back`. */
export const TIMING_SHAPES = [
  'create_many',
  'create',
  'read_back',
  'by_id',
  'author_kind',
  'kind_since',
  'tag',
  'count',
] as const

export type ShapeName = (typeof SHAPES)[number]
export type TimingShape = (typeof TIMING_SHAPES)[number]

export type Tag = [string, string]

export interface CorpusEvent {
  id: string
  pubkey: string
  created_at: number
  kind: number
  tags: Tag[]
  content: string
  sig: string
}

export interface SubscriptionFilter {
  ids?: string[]
  kinds?: number[]
  since?: number
  until?: number
  authors?: string[]
  limit?: number
  [tag: `#${string}`]: string[] | undefined
}

export interface ShapeCounts {
  name: ShapeName
  count: number
  rows: number
}

export interface Samples {
  values: number[]
  rows: number
}

export interface Timing {
  ops: number
  p50_us: number
  p95_us: number
  p99_us: number
  per_second: number
  rows_per_second: number
}

export interface Band {
  median: number
  p10: number
  p90: number
}

export interface ShapeBands {
  per_second: Band
  rows_per_second: Band
  p50_us: Band
  p95_us: Band
  p99_us: Band
}

export interface Run {
  event_count_read_back: number
  shapes: ShapeCounts[]
  timings: Record<string, Samples>
}

export interface Report {
  backend: string
  seed: number
  events: number
  repeat_count: number
  event_count_read_back: number
  shapes: ShapeCounts[]
  timings: Record<string, Timing>
  bands: Record<string, ShapeBands>
  repeat_shapes: ShapeCounts[][]
  repeat_read_backs: number[]
}

export interface Machine {
  cpu_count: number
  cpu_model: string | null
  os: string
  arch: string
  profile: string
  load_1min: number | null
  load_1min_by_repeat: Array<number | null>
}

export interface StoreSize {
  data_bytes: number
  bytes_per_event: number
}

export interface Plan {
  events: number
  seed: number
  repeats: number
  out: string
}

interface Repository {
  create(event: CorpusEvent): Promise<number>
  createMany(events: CorpusEvent[]): Promise<number>
  findByFilters(filters: SubscriptionFilter[]): Promise<unknown[]>
  countByFilters(filters: SubscriptionFilter[]): Promise<number>
}

const U64_MASK = 0xffffffffffffffffn

/** The cycle position event `index` takes: the author ordinal plus the block it falls in. */
export const cyclePosition = (index: number): number =>
  ((index % AUTHOR_COUNT) + Math.floor(index / AUTHOR_COUNT)) % KIND_CYCLE.length

export const kindFor = (index: number): number => KIND_CYCLE[cyclePosition(index)]

/** Event `index`'s id: 32 bytes, index and seed little-endian in the first 16, rest zero. */
export const eventId = (index: number, seed: number): string => {
  const bytes = Buffer.alloc(32)
  bytes.writeBigUInt64LE(BigInt(index) & U64_MASK, 0)
  bytes.writeBigUInt64LE(BigInt(seed) & U64_MASK, 8)
  return bytes.toString('hex')
}

/** Author `author`'s pubkey: 32 bytes, author `u16` then seed `u64` little-endian, rest zero. */
export const authorPubkey = (author: number, seed: number): string => {
  const bytes = Buffer.alloc(32)
  bytes.writeUInt16LE(Number(BigInt(author) & 0xffffn), 0)
  bytes.writeBigUInt64LE(BigInt(seed) & U64_MASK, 2)
  return bytes.toString('hex')
}

export const createdAtFor = (index: number): number =>
  CREATED_AT_ANCHOR_UNIX - (index % CREATED_AT_WINDOW_SECS)

export const contentFor = (index: number): string =>
  `${index.toString(16).padStart(64, '0')}${'x'.repeat(CONTENT_LEN - 64)}`

export const tagsFor = (index: number): Tag[] => [['t', `bench-${index % TAG_VALUE_COUNT}`]]

/** Event `index` of the corpus, for seed `seed`: identical input, identical bytes. */
export const corpusEvent = (index: number, seed: number): CorpusEvent => ({
  id: eventId(index, seed),
  pubkey: authorPubkey(index % AUTHOR_COUNT, seed),
  created_at: createdAtFor(index),
  kind: kindFor(index),
  tags: tagsFor(index),
  content: contentFor(index),
  sig: '0'.repeat(128),
})

/** The `created_at` span the corpus covers: one second per event until the window is full. */
export const corpusSpan = (events: number): number => Math.min(events, CREATED_AT_WINDOW_SECS)

export const sinceFor = (iteration: number, events: number): number => {
  const span = corpusSpan(events)
  return CREATED_AT_ANCHOR_UNIX - span + Math.floor((iteration * span) / READ_ITERATIONS)
}

export const untilFor = (iteration: number, events: number): number => {
  const span = corpusSpan(events)
  return CREATED_AT_ANCHOR_UNIX - Math.floor((iteration * span) / COUNT_ITERATIONS)
}

/** The `by_id` iteration's target index, wrapping as a `u64` would rather than overflowing. */
export const byIdTarget = (iteration: number, events: number, seed: number): number => {
  const seedProduct = (BigInt(seed) * BigInt(BY_ID_STRIDE)) & U64_MASK
  const iterationProduct = (BigInt(iteration) * BigInt(BY_ID_STRIDE)) & U64_MASK
  const total = (seedProduct + iterationProduct + BigInt(BY_ID_OFFSET)) & U64_MASK
  return Number(total % BigInt(events))
}

/** One read shape's filter for one iteration. */
export const readFilters = (
  name: string,
  iteration: number,
  events: number,
  seed: number,
): SubscriptionFilter[] => {
  if (name === 'by_id') {
    return [{ ids: [eventId(byIdTarget(iteration, events, seed), seed)], limit: BY_ID_LIMIT }]
  }
  if (name === 'author_kind') {
    return [
      {
        authors: [authorPubkey(iteration % AUTHOR_COUNT, seed)],
        kinds: [TEXT_NOTE],
        limit: AUTHOR_KIND_LIMIT,
      },
    ]
  }
  if (name === 'kind_since') {
    return [{ kinds: [TEXT_NOTE], since: sinceFor(iteration, events), limit: KIND_SINCE_LIMIT }]
  }
  if (name === 'tag') {
    return [{ '#t': [`bench-${iteration % TAG_VALUE_COUNT}`], limit: TAG_LIMIT }]
  }
  return [{ kinds: [TEXT_NOTE], until: untilFor(iteration, events) }]
}

/** The limit a read shape carries, or `null` for the unbounded `count`. */
export const readLimit = (name: string): number | null => {
  if (name === 'by_id') return BY_ID_LIMIT
  if (name === 'author_kind') return AUTHOR_KIND_LIMIT
  if (name === 'kind_since') return KIND_SINCE_LIMIT
  if (name === 'tag') return TAG_LIMIT
  return null
}

/** `TEXT_NOTE` events in one whole block, whatever block it is. */
const textNotesPerBlock = (): number => {
  let matches = 0
  for (let author = 0; author < AUTHOR_COUNT; author++) {
    if (KIND_CYCLE[author % KIND_CYCLE.length] === TEXT_NOTE) {
      matches += 1
    }
  }
  return matches
}

/** `TEXT_NOTE` events among `count` consecutive authors of one block, starting at `firstAuthor`. */
const textNotesInBlock = (block: number, firstAuthor: number, count: number): number => {
  let matches = 0
  for (let offset = 0; offset < count; offset++) {
    const author = firstAuthor + offset
    if (KIND_CYCLE[(author + block) % KIND_CYCLE.length] === TEXT_NOTE) {
      matches += 1
    }
  }
  return matches
}

/** `TEXT_NOTE` events among the first `count` indices — an index range is a `created_at` range. */
const textNotesInRange = (lo: number, hi: number): number => {
  if (lo >= hi) {
    return 0
  }
  let index = lo
  let total = 0

  if (index < hi) {
    const block = Math.floor(index / AUTHOR_COUNT)
    const end = Math.min((block + 1) * AUTHOR_COUNT, hi)
    total += textNotesInBlock(block, index % AUTHOR_COUNT, end - index)
    index = end
  }

  const blocks = Math.floor((hi - index) / AUTHOR_COUNT)
  total += blocks * textNotesPerBlock()
  index += blocks * AUTHOR_COUNT

  if (index < hi) {
    total += textNotesInBlock(Math.floor(index / AUTHOR_COUNT), 0, hi - index)
  }
  return total
}

/** `TEXT_NOTE` events with `created_at >= since`. */
const textNotesSince = (events: number, since: number): number => {
  const window = CREATED_AT_WINDOW_SECS
  const newest = CREATED_AT_ANCHOR_UNIX - since
  if (newest < 0) {
    return 0
  }
  if (newest >= window) {
    return textNotesInRange(0, events)
  }
  let total = 0
  let cycle = 0
  while (cycle * window < events) {
    const start = cycle * window
    const end = Math.min(start + newest + 1, events)
    total += textNotesInRange(start, end)
    cycle += 1
  }
  return total
}

/** `TEXT_NOTE` events with `created_at <= until`. */
const textNotesUntil = (events: number, until: number): number => {
  const window = CREATED_AT_WINDOW_SECS
  const oldest = CREATED_AT_ANCHOR_UNIX - until
  if (oldest <= 0) {
    return textNotesInRange(0, events)
  }
  if (oldest >= window) {
    return 0
  }
  let total = 0
  let cycle = 0
  while (cycle * window < events) {
    const start = cycle * window + oldest
    const end = Math.min((cycle + 1) * window, events)
    if (start < end) {
      total += textNotesInRange(start, end)
    }
    cycle += 1
  }
  return total
}

const TEXT_NOTE_CYCLE_COUNT = KIND_CYCLE.filter((kind) => kind === TEXT_NOTE).length

/** Corpus events a shape's filter matches in one iteration, before the limit. */
export const expectedMatches = (name: string, iteration: number, events: number): number => {
  if (name === 'by_id') {
    return 1
  }
  if (name === 'author_kind') {
    const author = iteration % AUTHOR_COUNT
    if (author >= events) {
      return 0
    }
    const sorties = Math.ceil((events - author) / AUTHOR_COUNT)
    const decades = Math.floor(sorties / KIND_CYCLE.length)
    let matches = decades * TEXT_NOTE_CYCLE_COUNT
    for (let offset = 0; offset < sorties % KIND_CYCLE.length; offset++) {
      if (KIND_CYCLE[(author + offset) % KIND_CYCLE.length] === TEXT_NOTE) {
        matches += 1
      }
    }
    return matches
  }
  if (name === 'tag') {
    const value = iteration % TAG_VALUE_COUNT
    if (value >= events) {
      return 0
    }
    return Math.floor((events - 1 - value) / TAG_VALUE_COUNT) + 1
  }
  if (name === 'kind_since') {
    return textNotesSince(events, sinceFor(iteration, events))
  }
  return textNotesUntil(events, untilFor(iteration, events))
}

/** The corpus-derived count and rows each read shape and count must record. */
export const expectedShapeTotals = (
  events: number,
): Record<(typeof READ_SHAPES)[number] | 'count', { count: number; rows: number }> => {
  const readTotals = (name: (typeof READ_SHAPES)[number]): { count: number; rows: number } => {
    const limit = readLimit(name) ?? Number.POSITIVE_INFINITY
    let rows = 0
    for (let iteration = 0; iteration < READ_ITERATIONS; iteration++) {
      rows += Math.min(expectedMatches(name, iteration, events), limit)
    }
    return { count: READ_ITERATIONS, rows }
  }
  let countRows = 0
  for (let iteration = 0; iteration < COUNT_ITERATIONS; iteration++) {
    countRows += expectedMatches('count', iteration, events)
  }
  return {
    by_id: readTotals('by_id'),
    author_kind: readTotals('author_kind'),
    kind_since: readTotals('kind_since'),
    tag: readTotals('tag'),
    count: { count: COUNT_ITERATIONS, rows: countRows },
  }
}

/** Nearest rank over sorted samples: index `ceil(p/100 * n) - 1` clamped into the list. */
export const nearestRank = (sorted: number[], p: number): number => {
  const len = sorted.length
  if (len === 0) {
    return 0
  }
  const rank = Math.ceil((p * len) / 100) - 1
  return sorted[Math.min(Math.max(rank, 0), len - 1)]
}

export const timingFromSamples = (samples: Samples): Timing => {
  const sorted = [...samples.values].sort((left, right) => left - right)
  const total = sorted.reduce((sum, value) => sum + value, 0)
  const ops = sorted.length
  return {
    ops,
    p50_us: nearestRank(sorted, 50),
    p95_us: nearestRank(sorted, 95),
    p99_us: nearestRank(sorted, 99),
    per_second: Math.floor((ops * 1_000_000) / Math.max(total, 1)),
    rows_per_second: Math.floor((samples.rows * 1_000_000) / Math.max(total, 1)),
  }
}

export const bandFromValues = (values: number[]): Band => {
  const sorted = [...values].sort((left, right) => left - right)
  return {
    median: nearestRank(sorted, 50),
    p10: nearestRank(sorted, 10),
    p90: nearestRank(sorted, 90),
  }
}

export const shapeBandsFromTimings = (timings: Timing[]): ShapeBands => {
  const values = (pick: (timing: Timing) => number): number[] => timings.map(pick)
  return {
    per_second: bandFromValues(values((timing) => timing.per_second)),
    rows_per_second: bandFromValues(values((timing) => timing.rows_per_second)),
    p50_us: bandFromValues(values((timing) => timing.p50_us)),
    p95_us: bandFromValues(values((timing) => timing.p95_us)),
    p99_us: bandFromValues(values((timing) => timing.p99_us)),
  }
}

/** The workload the run measured, echoed so the artifact carries its own definition. */
export const workload = (repeatCount: number) => ({
  corpus: {
    authors: AUTHOR_COUNT,
    kind_cycle: [...KIND_CYCLE],
    content_len: CONTENT_LEN,
    tag_value_count: TAG_VALUE_COUNT,
    created_at_anchor_unix: CREATED_AT_ANCHOR_UNIX,
    created_at_window_secs: CREATED_AT_WINDOW_SECS,
  },
  writes: {
    create_many_batch: WRITE_BATCH,
    ingest_events: INGEST_EVENTS,
  },
  reads: {
    iterations: READ_ITERATIONS,
    counts: COUNT_ITERATIONS,
    by_id_stride: BY_ID_STRIDE,
    by_id_offset: BY_ID_OFFSET,
    limits: {
      by_id: BY_ID_LIMIT,
      author_kind: AUTHOR_KIND_LIMIT,
      kind_since: KIND_SINCE_LIMIT,
      tag: TAG_LIMIT,
    },
  },
  concurrency: 1,
  repeats: repeatCount,
})

export const reportFromRuns = (
  backend: string,
  seed: number,
  events: number,
  first: Run,
  rest: Run[],
): Report => {
  const runs = [first, ...rest]
  const timings: Record<string, Timing> = {}
  for (const [name, samples] of Object.entries(first.timings)) {
    timings[name] = timingFromSamples(samples)
  }

  const perRepeat: Record<string, Timing[]> = {}
  for (const run of runs) {
    for (const [name, samples] of Object.entries(run.timings)) {
      if (!perRepeat[name]) {
        perRepeat[name] = []
      }
      perRepeat[name].push(timingFromSamples(samples))
    }
  }

  const bands: Record<string, ShapeBands> = {}
  for (const [name, repeatTimings] of Object.entries(perRepeat)) {
    bands[name] = shapeBandsFromTimings(repeatTimings)
  }

  return {
    backend,
    seed,
    events,
    repeat_count: runs.length,
    event_count_read_back: first.event_count_read_back,
    shapes: first.shapes,
    timings,
    bands,
    repeat_shapes: runs.map((run) => run.shapes),
    repeat_read_backs: runs.map((run) => run.event_count_read_back),
  }
}

/** Everything that can differ between two runs: host, store size, timings and repeat bands. */
export const volatileJson = (report: Report, machine: Machine, store: StoreSize | null = null) => {
  const timings: Record<string, unknown> = {}
  for (const [name, timing] of Object.entries(report.timings)) {
    timings[name] = {
      ops: timing.ops,
      p50_us: timing.p50_us,
      p95_us: timing.p95_us,
      p99_us: timing.p99_us,
      per_second: timing.per_second,
      rows_per_second: timing.rows_per_second,
    }
  }

  const repeats: Record<string, unknown> = {}
  for (const [name, bands] of Object.entries(report.bands)) {
    repeats[name] = {
      per_second: bands.per_second,
      rows_per_second: bands.rows_per_second,
      p50_us: bands.p50_us,
      p95_us: bands.p95_us,
      p99_us: bands.p99_us,
    }
  }

  return {
    machine,
    store: store
      ? { data_bytes: store.data_bytes, bytes_per_event: store.bytes_per_event }
      : { data_bytes: null, bytes_per_event: null },
    timings,
    repeats,
  }
}

export const artifactJson = (report: Report, volatile: unknown) => ({
  schema: ARTIFACT_SCHEMA,
  backend: report.backend,
  seed: report.seed,
  events: report.events,
  event_count_read_back: report.event_count_read_back,
  workload: workload(report.repeat_count),
  shapes: report.shapes.map((shape) => ({
    shape: shape.name,
    count: shape.count,
    rows: shape.rows,
  })),
  volatile,
})

/** Replaces the database segment of a PostgreSQL URL, keeping scheme, authority and query. */
export const withDatabase = (url: string, database: string): string => {
  const queryIndex = url.indexOf('?')
  const prefix = queryIndex === -1 ? url : url.slice(0, queryIndex)
  const query = queryIndex === -1 ? '' : url.slice(queryIndex)
  const schemeEnd = prefix.indexOf('://')
  const authorityStart = schemeEnd === -1 ? 0 : schemeEnd + 3
  const slash = prefix.lastIndexOf('/')
  const base = slash >= authorityStart ? prefix.slice(0, slash) : prefix
  return `${base}/${database}${query}`
}

/** The administrative database URL the harness creates its scratch database through. */
export const requireParityAdminUrl = (env: NodeJS.ProcessEnv = process.env): string => {
  const url = env.PARITY_ADMIN_URL
  if (url === undefined || url.trim() === '') {
    throw new Error(
      'PARITY_ADMIN_URL must name an administrative database, e.g. postgres://postgres:postgres@host:5432/postgres',
    )
  }
  return url
}

/** The disposable scratch database URL derived from the administrative URL. */
export const scratchDatabaseUrl = (adminUrl: string): string =>
  withDatabase(adminUrl, SCRATCH_DATABASE)

/**
 * Knex options for a one-shot CLI connection. `connectionTimeoutMillis` bounds the underlying pg
 * socket connect itself — `acquireTimeoutMillis`/`acquireConnectionTimeout` below only bound how
 * long the knex/tarn pool waits for a connection, not the connect() call in flight underneath.
 * Without it an unreachable host leaves that connect() pending forever, so destroy() never
 * resolves and the process hangs instead of exiting (the pattern in
 * `src/cli/commands/invite.ts`'s `openInviteDbClient`, see #739/#740).
 */
export const oneShotDbConfig = (connectionString: string) => ({
  client: 'pg',
  connection: { connectionString, connectionTimeoutMillis: ONE_SHOT_DB_TIMEOUT_MS },
  pool: {
    min: 0,
    max: 1,
    idleTimeoutMillis: 1000,
    acquireTimeoutMillis: ONE_SHOT_DB_TIMEOUT_MS,
    propagateCreateError: true,
  },
  acquireConnectionTimeout: ONE_SHOT_DB_TIMEOUT_MS,
})

export const parseArgs = (argv: string[]): Plan => {
  let events: number | undefined
  let seed = DEFAULT_SEED
  let repeats = DEFAULT_REPEATS
  let out: string | undefined

  const integer = (flag: string, value: string): number => {
    if (!/^-?\d+$/.test(value)) {
      throw new Error(`${flag} must be an integer, got ${JSON.stringify(value)}`)
    }
    const parsed = Number(value)
    if (!Number.isSafeInteger(parsed)) {
      throw new Error(`${flag} is not a safe integer: ${value}`)
    }
    return parsed
  }

  for (let index = 0; index < argv.length; index++) {
    const flag = argv[index]
    const value = argv[index + 1]
    if (flag !== '--events' && flag !== '--seed' && flag !== '--repeats' && flag !== '--out') {
      throw new Error(`unknown argument ${JSON.stringify(flag)}`)
    }
    if (value === undefined) {
      throw new Error(`${flag} needs a value`)
    }
    index++
    if (flag === '--events') {
      events = integer(flag, value)
    } else if (flag === '--seed') {
      seed = integer(flag, value)
    } else if (flag === '--repeats') {
      repeats = integer(flag, value)
    } else {
      out = value
    }
  }

  if (events === undefined) {
    throw new Error('--events is required')
  }
  if (events <= INGEST_EVENTS) {
    throw new Error(
      `--events ${events} is below the minimum of ${INGEST_EVENTS + 1}: the ingest phase measures the last ${INGEST_EVENTS} events and the bulk phase needs at least one more to load`,
    )
  }
  if (seed < 0) {
    throw new Error('--seed must be a non-negative integer')
  }
  if (repeats < 1) {
    throw new Error('--repeats must be at least 1')
  }
  if (out === undefined || out === '') {
    throw new Error('--out is required')
  }

  return { events, seed, repeats, out }
}

export const readLoad1min = (): number | null => {
  try {
    const load = fs.readFileSync('/proc/loadavg', 'utf8').split(/\s+/)[0]
    const value = Number(load)
    return Number.isFinite(value) ? value : null
  } catch {
    return null
  }
}

export const readCpuModel = (): string | null => {
  try {
    const info = fs.readFileSync('/proc/cpuinfo', 'utf8')
    for (const line of info.split('\n')) {
      if (!line.startsWith('model name')) continue
      const separator = line.indexOf(':')
      if (separator >= 0) {
        return line.slice(separator + 1).trim()
      }
    }
    return null
  } catch {
    return null
  }
}

export const mapArch = (arch: string): string => {
  if (arch === 'x64') return 'x86_64'
  if (arch === 'arm64') return 'aarch64'
  return arch
}

export const hostMachine = (loads: Array<number | null>): Machine => ({
  cpu_count: os.cpus().length,
  cpu_model: readCpuModel(),
  os: process.platform,
  arch: mapArch(process.arch),
  profile: 'node',
  load_1min: loads.length > 0 ? loads[0] : null,
  load_1min_by_repeat: loads,
})

const elapsedUs = (started: bigint): number => Number((process.hrtime.bigint() - started) / 1000n)

/** Runs the seven shapes plus the unbounded read-back once, one sample per operation. */
export const measureRun = async (
  repository: Repository,
  events: number,
  seed: number,
): Promise<Run> => {
  const bulkEvents = events - INGEST_EVENTS
  const timings: Record<string, Samples> = {}
  const shapes: ShapeCounts[] = []

  // 1. Bulk load: the first `events - INGEST_EVENTS` events, one `createMany` per batch.
  {
    const values: number[] = []
    let rows = 0
    let count = 0
    let index = 0
    while (index < bulkEvents) {
      const end = Math.min(index + WRITE_BATCH, bulkEvents)
      const batch: CorpusEvent[] = []
      for (let cursor = index; cursor < end; cursor++) {
        batch.push(corpusEvent(cursor, seed))
      }
      const started = process.hrtime.bigint()
      const inserted = await repository.createMany(batch)
      values.push(elapsedUs(started))
      rows += inserted
      count += 1
      index = end
    }
    timings.create_many = { values, rows }
    shapes.push({ name: 'create_many', count, rows })
  }

  // 2. Ingest: the corpus tail, one `create` per call.
  {
    const values: number[] = []
    let rows = 0
    for (let index = bulkEvents; index < events; index++) {
      const record = corpusEvent(index, seed)
      const started = process.hrtime.bigint()
      const inserted = await repository.create(record)
      values.push(elapsedUs(started))
      rows += inserted
    }
    timings.create = { values, rows }
    shapes.push({ name: 'create', count: INGEST_EVENTS, rows })
  }

  // 3. Read the whole corpus back once, which is what the unbounded count costs.
  const readBackStarted = process.hrtime.bigint()
  const event_count_read_back = await repository.countByFilters([{}])
  timings.read_back = { values: [elapsedUs(readBackStarted)], rows: event_count_read_back }

  // 4. The four REQ read shapes, every target and window derived from the iteration and seed.
  for (const name of READ_SHAPES) {
    const values: number[] = []
    let rows = 0
    for (let iteration = 0; iteration < READ_ITERATIONS; iteration++) {
      const filters = readFilters(name, iteration, events, seed)
      const started = process.hrtime.bigint()
      const records = await repository.findByFilters(filters)
      values.push(elapsedUs(started))
      rows += records.length
    }
    timings[name] = { values, rows }
    shapes.push({ name, count: READ_ITERATIONS, rows })
  }

  // 5. The count shape, which carries no limit and no order.
  {
    const values: number[] = []
    let rows = 0
    for (let iteration = 0; iteration < COUNT_ITERATIONS; iteration++) {
      const filters = readFilters('count', iteration, events, seed)
      const started = process.hrtime.bigint()
      const counted = await repository.countByFilters(filters)
      values.push(elapsedUs(started))
      rows += counted
    }
    timings.count = { values, rows }
    shapes.push({ name: 'count', count: COUNT_ITERATIONS, rows })
  }

  return { event_count_read_back, shapes, timings }
}

const shapeOf = (report: Report, name: string): { name: string; count: number; rows: number } =>
  report.shapes.find((shape) => shape.name === name) ?? { name, count: 0, rows: 0 }

/** Every integrity check the harness makes; an empty list means the run recorded what it must. */
export const verifyReport = (report: Report): string[] => {
  const failures: string[] = []
  const check = (field: string, expected: string | number, got: string | number): void => {
    if (expected !== got) {
      failures.push(`verify failed: ${field}: expected ${expected}, got ${got}`)
    }
  }

  const names = report.shapes.map((shape) => shape.name)
  if (names.join(', ') !== SHAPES.join(', ')) {
    failures.push(
      `verify failed: shapes: expected ${SHAPES.join(', ')}, got ${names.join(', ')}`,
    )
  }

  check('event_count_read_back', report.events, report.event_count_read_back)

  const bulkEvents = report.events - INGEST_EVENTS
  const createMany = shapeOf(report, 'create_many')
  const create = shapeOf(report, 'create')
  check(
    'shapes[create_many].rows + shapes[create].rows',
    report.events,
    createMany.rows + create.rows,
  )
  check('shapes[create].rows', create.count, create.rows)
  check('shapes[create_many].rows', bulkEvents, createMany.rows)
  check('shapes[create_many].count', Math.ceil(bulkEvents / WRITE_BATCH), createMany.count)

  const expected = expectedShapeTotals(report.events)
  for (const name of READ_SHAPES) {
    const shape = shapeOf(report, name)
    check(`shapes[${name}].rows`, expected[name].rows, shape.rows)
    check(`shapes[${name}].count`, expected[name].count, shape.count)
  }
  const countShape = shapeOf(report, 'count')
  check('shapes[count].rows', expected.count.rows, countShape.rows)
  check('shapes[count].count', expected.count.count, countShape.count)

  for (const shape of report.shapes) {
    if (shape.rows === 0) {
      failures.push(`verify failed: shapes[${shape.name}].rows: expected > 0, got 0`)
    }
  }

  for (const [name, timing] of Object.entries(report.timings)) {
    if (!(timing.p99_us >= timing.p95_us && timing.p95_us >= timing.p50_us)) {
      failures.push(
        `verify failed: volatile.timings[${name}]: expected p99_us >= p95_us >= p50_us, got ${timing.p99_us} >= ${timing.p95_us} >= ${timing.p50_us}`,
      )
    }
    if (timing.ops === 0) {
      failures.push(`verify failed: volatile.timings[${name}].ops: expected > 0, got 0`)
    }
  }

  for (const [name, bands] of Object.entries(report.bands)) {
    for (const [metric, band] of Object.entries(bands)) {
      if (!(band.p10 <= band.median && band.median <= band.p90)) {
        failures.push(
          `verify failed: volatile.repeats[${name}].${metric}: expected p10 <= median <= p90, got ${band.p10} <= ${band.median} <= ${band.p90}`,
        )
      }
    }
  }

  report.repeat_read_backs.forEach((count, index) => {
    check(`repeats[${index}].event_count_read_back`, report.events, count)
  })

  report.repeat_shapes.forEach((shapes, index) => {
    if (index === 0) return
    if (shapes.length !== report.shapes.length) {
      failures.push(
        `verify failed: repeats[${index}].shapes: expected ${report.shapes.length} shapes, got ${shapes.length}`,
      )
    }
    shapes.forEach((shape, position) => {
      const first = report.shapes[position]
      if (
        !first ||
        first.name !== shape.name ||
        first.count !== shape.count ||
        first.rows !== shape.rows
      ) {
        failures.push(
          `verify failed: repeats[${index}].shapes[${shape.name}]: expected count ${first?.count ?? 0} rows ${first?.rows ?? 0}, got count ${shape.count} rows ${shape.rows}`,
        )
      }
    })
  })

  return failures
}

export const runCli = async (argv: string[]): Promise<number> => {
  const plan = parseArgs(argv)
  const adminUrl = requireParityAdminUrl()
  const scratchUrl = scratchDatabaseUrl(adminUrl)

  const parent = path.dirname(path.resolve(plan.out))
  if (!fs.existsSync(parent) || !fs.statSync(parent).isDirectory()) {
    throw new Error(`--out ${plan.out}: ${parent} is not a directory`)
  }
  if (fs.existsSync(plan.out) && fs.statSync(plan.out).isDirectory()) {
    throw new Error(`--out ${plan.out} is a directory, and the artifact is one file`)
  }

  // Drop, create and migrate the scratch database through its own connections before any
  // repository client is built, so a failure stops the run before the first TRUNCATE.
  const knex = require('knex')
  const admin = knex(oneShotDbConfig(adminUrl))
  try {
    await admin.raw(`DROP DATABASE IF EXISTS ${SCRATCH_DATABASE} WITH (FORCE)`)
    await admin.raw(`CREATE DATABASE ${SCRATCH_DATABASE}`)
  } finally {
    await admin.destroy()
  }

  const migration = knex({
    ...oneShotDbConfig(scratchUrl),
    migrations: {
      directory: path.resolve(__dirname, '../migrations'),
      tableName: 'knex_migrations',
      loadExtensions: ['.js'],
    },
  })
  try {
    await migration.migrate.latest()
  } finally {
    await migration.destroy()
  }

  // The baseline client reads DB_URI and the read-replica switch from the process environment;
  // pin both to the scratch database so external DB_* settings cannot redirect the benchmark.
  process.env.DB_URI = scratchUrl
  process.env.READ_REPLICA_ENABLED = 'false'

  // Required lazily so importing this module for its pure functions does not load the baseline
  // database client or any connection configuration.
  const { getMasterDbClient, getReadReplicaDbClient } = require('../src/database/client')
  const { EventRepository } = require('../src/repositories/event-repository')

  const master = getMasterDbClient()
  const replica = getReadReplicaDbClient()
  const repository = new EventRepository(master, replica)

  try {
    const loads: Array<number | null> = []
    let first: Run | null = null
    const rest: Run[] = []

    for (let repeat = 0; repeat < plan.repeats; repeat++) {
      loads.push(readLoad1min())
      await master.raw('TRUNCATE TABLE events, event_tags')
      const measured = await measureRun(repository, plan.events, plan.seed)
      if (first === null) {
        first = measured
      } else {
        rest.push(measured)
      }
    }

    if (first === null) {
      throw new Error('--repeats must be at least 1')
    }
    const report = reportFromRuns('postgres', plan.seed, plan.events, first, rest)
    const artifact = artifactJson(report, volatileJson(report, hostMachine(loads)))
    fs.writeFileSync(plan.out, `${JSON.stringify(artifact, null, 2)}\n`)

    const failures = verifyReport(report)
    for (const failure of failures) {
      console.error(failure)
    }
    if (failures.length > 0) {
      console.error(
        `wrote ${plan.out}; verify: ${failures.length} check${failures.length === 1 ? '' : 's'} failed`,
      )
      return 1
    }
    console.error(`wrote ${plan.out}; verify: passed`)
    return 0
  } finally {
    if (replica !== master && typeof replica.destroy === 'function') {
      await replica.destroy()
    }
    if (typeof master.destroy === 'function') {
      await master.destroy()
    }
  }
}

if (require.main === module) {
  runCli(process.argv.slice(2)).then(
    (code) => {
      process.exitCode = code
    },
    (error) => {
      console.error(`ts-pg-bench: ${error instanceof Error ? error.message : String(error)}`)
      process.exitCode = 2
    },
  )
}
