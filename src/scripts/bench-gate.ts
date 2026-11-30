import fs from 'node:fs'

/**
 * The cutover gate for #868: two schema-2 benchmark artifacts in, one verdict out.
 *
 * REQ: each of `by_id`, `author_kind`, `kind_since`, `tag` must have its p95 band within 1.5x of
 * the Postgres band's, and the band is tested twice — at its median and at its failing edge
 * (`p90`) — each against that same bound. Ingest: `create`'s `per_second` band must be at or
 * above 1x the Postgres band's, tested at its median and at its failing edge (`p10`). An item
 * whose median is inside the bound but whose failing edge is outside it is a straddle, and a
 * straddle fails: the worst repeat is not evidence that the shape sits inside the margin.
 */

/** The artifact layout version this gate reads (`ARTIFACT_SCHEMA`, bench.rs:87). */
const ARTIFACT_SCHEMA = 2

/** #868's two corpora: the only corpus sizes the rule covers. */
const COVERED_CORPORA = [1_000_000, 10_000_000]

/** The REQ read shapes: the four that reach `find_by_filters` (bench.rs:1073). */
const REQ_SHAPES = ['by_id', 'author_kind', 'kind_since', 'tag']

/** The ingest shape: the corpus's last thousand events, one `create` each (bench.rs:1044-1055). */
const INGEST_SHAPE = 'create'

/** REQ p95 bound: `lmdb <= 1.5 x postgres`, as integer cross-multiplication. */
const REQ_MARGIN_DEN = 2
const REQ_MARGIN_NUM = 3

/** Ingest floor: `lmdb >= 1 x postgres`, as integer cross-multiplication. */
const INGEST_FLOOR = 1

/** A gated LMDB band needs three repeats: one or two is a point or a pair, never a straddle. */
const MIN_LMDB_REPEATS = 3

/** The rig's seven shapes, in its fixed order (`SHAPES`, bench.rs:108-116). */
const SHAPES = ['create_many', 'create', 'by_id', 'author_kind', 'kind_since', 'tag', 'count']

/** The three fields of a band, in the order the artifact writes them. */
const BAND_FIELDS = ['median', 'p10', 'p90']

/** The `machine` fields the gate requires; only `profile` is compared. */
const MACHINE_FIELDS = ['cpu_model', 'os', 'arch', 'profile']

type Band = { median: number; p10: number; p90: number }

type Artifact = { path: string; document: Record<string, any> }

type Difference = { path: string; left: unknown; right: unknown }

const isRecord = (value: unknown): value is Record<string, any> =>
  typeof value === 'object' && value !== null && !Array.isArray(value)

/** A refusal is a thrown message; the entry point turns it into one stderr line and exit 2. */
const refuse = (detail: string): never => {
  throw new Error(detail)
}

const renderJson = (value: unknown): string => (value === undefined ? 'absent' : JSON.stringify(value))

/**
 * Exactly two positional arguments, each taken as a path whatever it starts with. Neither order
 * nor any flag assigns a role: each artifact's `backend` field does.
 */
export const parseGateArgs = (argv: string[]): string[] => {
  if (argv.length !== 2) {
    refuse(`expected exactly two artifact paths, got ${argv.length}`)
  }
  return argv
}

const readArtifact = (artifactPath: string): Artifact => {
  let text: string
  try {
    text = fs.readFileSync(artifactPath, 'utf8')
  } catch {
    return refuse(`cannot read ${artifactPath}`)
  }

  let document: unknown
  try {
    document = JSON.parse(text)
  } catch {
    return refuse(`cannot parse ${artifactPath} as JSON`)
  }

  if (!isRecord(document)) {
    return refuse(`${artifactPath} is not a JSON object`)
  }

  return { path: artifactPath, document }
}

const assertSchema = (artifact: Artifact): void => {
  if (artifact.document.schema !== ARTIFACT_SCHEMA) {
    refuse(`${artifact.path}: schema ${renderJson(artifact.document.schema)} is not supported (this gate reads schema 2)`)
  }
}

const deepEqual = (left: unknown, right: unknown): boolean => {
  if (left === right) {
    return true
  }

  if (Array.isArray(left) || Array.isArray(right)) {
    if (!Array.isArray(left) || !Array.isArray(right) || left.length !== right.length) {
      return false
    }

    return left.every((value, index) => deepEqual(value, right[index]))
  }

  if (isRecord(left) && isRecord(right)) {
    const keys = new Set([...Object.keys(left), ...Object.keys(right)])
    if (keys.size !== Object.keys(left).length || keys.size !== Object.keys(right).length) {
      return false
    }

    return [...keys].every((key) => deepEqual(left[key], right[key]))
  }

  return false
}

/**
 * The first difference between two `workload` echoes, in lexicographic key order, by dotted path.
 * Arrays compare element-wise and in order; `workload.repeats` is excluded at the top level,
 * because how many times each backend was measured is not what was measured.
 */
const findDifference = (left: unknown, right: unknown, path: string, topLevel = false): Difference | undefined => {
  if (isRecord(left) && isRecord(right)) {
    const keys = [...new Set([...Object.keys(left), ...Object.keys(right)])]
      .filter((key) => !(topLevel && key === 'repeats'))
      .sort()

    for (const key of keys) {
      const found = findDifference(left[key], right[key], `${path}.${key}`)
      if (found !== undefined) {
        return found
      }
    }

    return undefined
  }

  return deepEqual(left, right) ? undefined : { path, left, right }
}

const workloadOf = (artifact: Artifact): Record<string, any> => {
  if (!isRecord(artifact.document.workload)) {
    return refuse(`${artifact.path}: workload is not a JSON object`)
  }

  return artifact.document.workload
}

const machineOf = (artifact: Artifact): Record<string, any> => {
  const { volatile } = artifact.document
  if (!isRecord(volatile) || !isRecord(volatile.machine)) {
    return refuse(`${artifact.path}: volatile.machine is missing`)
  }

  return volatile.machine
}

const shapeNamesOf = (artifact: Artifact): string[] => {
  const rows = artifact.document.shapes
  if (!Array.isArray(rows)) {
    return refuse(`${artifact.path}: shapes is not a JSON array`)
  }

  return rows.map((row) => {
    if (!isRecord(row) || typeof row.shape !== 'string') {
      return refuse(`${artifact.path}: shapes carries a row without a shape name`)
    }

    return row.shape
  })
}

/** One band, refused unless it is three non-negative safe integers ordered `p10 <= median <= p90`. */
const bandOf = (artifact: Artifact, shape: string, metric: string): Band => {
  const repeats = artifact.document.volatile?.repeats
  const metrics = isRecord(repeats) ? repeats[shape] : undefined
  const band = isRecord(metrics) ? metrics[metric] : undefined
  if (!isRecord(band)) {
    return refuse(`${artifact.path}: volatile.repeats.${shape}.${metric} is missing`)
  }

  for (const field of BAND_FIELDS) {
    if (!Number.isSafeInteger(band[field]) || band[field] < 0) {
      return refuse(`${artifact.path}: volatile.repeats.${shape}.${metric}.${field} is not a non-negative integer`)
    }
  }

  if (!(band.p10 <= band.median && band.median <= band.p90)) {
    return refuse(`${artifact.path}: volatile.repeats.${shape}.${metric} is not ordered p10 <= median <= p90`)
  }

  return { median: band.median, p10: band.p10, p90: band.p90 }
}

const reqVerdict = (lmdb: Band, postgres: Band): string => {
  const medianWithin = lmdb.median * REQ_MARGIN_DEN <= postgres.median * REQ_MARGIN_NUM
  const edgeWithin = lmdb.p90 * REQ_MARGIN_DEN <= postgres.p90 * REQ_MARGIN_NUM

  if (medianWithin && edgeWithin) {
    return 'within 1.5x'
  }

  return medianWithin ? 'straddle 1.5x' : 'outside 1.5x'
}

const ingestVerdict = (lmdb: Band, postgres: Band): string => {
  const medianAtOrAbove = lmdb.median * INGEST_FLOOR >= postgres.median * INGEST_FLOOR
  const edgeAtOrAbove = lmdb.p10 * INGEST_FLOOR >= postgres.p10 * INGEST_FLOOR

  if (medianAtOrAbove && edgeAtOrAbove) {
    return 'at or above 1.0x'
  }

  return medianAtOrAbove ? 'straddle 1.0x' : 'below 1.0x'
}

const describeMachine = (artifact: Artifact): string => {
  const machine = machineOf(artifact)
  return `${machine.cpu_model} (${machine.os} ${machine.arch}, profile ${machine.profile})`
}

export const runBenchGate = async (argv: string[] = process.argv.slice(2)): Promise<number> => {
  try {
    const [firstPath, secondPath] = parseGateArgs(argv)
    const first = readArtifact(firstPath)
    const second = readArtifact(secondPath)
    const artifacts = [first, second]

    for (const artifact of artifacts) {
      assertSchema(artifact)
    }

    for (const artifact of artifacts) {
      const events = artifact.document.events
      if (!COVERED_CORPORA.includes(events)) {
        refuse(`${artifact.path}: events ${renderJson(events)} is not a corpus the rule covers (covered: 1000000, 10000000)`)
      }
    }

    if (first.document.events !== second.document.events) {
      refuse(`artifacts name different corpora: ${first.document.events} and ${second.document.events}`)
    }

    for (const artifact of artifacts) {
      if (!Number.isSafeInteger(artifact.document.seed)) {
        refuse(`${artifact.path}: seed is not an integer`)
      }
    }

    if (first.document.seed !== second.document.seed) {
      refuse(`artifacts name different seeds: ${first.document.seed} and ${second.document.seed}`)
    }

    const backends = artifacts.map((artifact) => artifact.document.backend)
    const lmdbArtifacts = artifacts.filter((artifact) => artifact.document.backend === 'lmdb')
    const postgresArtifacts = artifacts.filter((artifact) => artifact.document.backend === 'postgres')
    if (lmdbArtifacts.length !== 1 || postgresArtifacts.length !== 1) {
      refuse(`expected one lmdb and one postgres artifact, got ${backends[0]} and ${backends[1]}`)
    }

    const [lmdbArtifact] = lmdbArtifacts
    const [postgresArtifact] = postgresArtifacts

    const lmdbWorkload = workloadOf(lmdbArtifact)
    const repeats = lmdbWorkload.repeats
    if (!Number.isSafeInteger(repeats)) {
      refuse(`${lmdbArtifact.path}: workload.repeats is not a non-negative integer`)
    }

    if (repeats < MIN_LMDB_REPEATS) {
      refuse(`${lmdbArtifact.path}: workload.repeats ${repeats} is below the minimum of 3`)
    }

    const difference = findDifference(workloadOf(first), workloadOf(second), 'workload', true)
    if (difference !== undefined) {
      refuse(`${difference.path} differs: ${renderJson(difference.left)} and ${renderJson(difference.right)}`)
    }

    for (const artifact of artifacts) {
      const machine = machineOf(artifact)
      for (const field of MACHINE_FIELDS) {
        if (!(field in machine)) {
          refuse(`${artifact.path}: volatile.machine.${field} is missing`)
        }

        if (typeof machine[field] !== 'string') {
          refuse(`${artifact.path}: volatile.machine.${field} is not a string`)
        }
      }
    }

    if (machineOf(first).profile !== machineOf(second).profile) {
      refuse(`volatile.machine.profile differs: ${renderJson(machineOf(first).profile)} and ${renderJson(machineOf(second).profile)}`)
    }

    for (const artifact of artifacts) {
      const names = shapeNamesOf(artifact)
      for (const name of SHAPES) {
        if (!names.includes(name)) {
          refuse(`${artifact.path}: shape ${name} is missing`)
        }
      }

      for (const name of names) {
        if (!SHAPES.includes(name)) {
          refuse(`${artifact.path}: shape ${name} is not a schema-2 shape`)
        }
      }
    }

    const reqBands = REQ_SHAPES.map((shape) => ({
      shape,
      lmdb: bandOf(lmdbArtifact, shape, 'p95_us'),
      postgres: bandOf(postgresArtifact, shape, 'p95_us'),
    }))
    const ingestBands = {
      lmdb: bandOf(lmdbArtifact, INGEST_SHAPE, 'per_second'),
      postgres: bandOf(postgresArtifact, INGEST_SHAPE, 'per_second'),
    }

    const lines = [
      `hosts: lmdb ${describeMachine(lmdbArtifact)}; postgres ${describeMachine(postgresArtifact)}`,
    ]
    let passed = true

    for (const item of reqBands) {
      const verdict = reqVerdict(item.lmdb, item.postgres)
      passed = passed && verdict === 'within 1.5x'
      lines.push(
        `req ${item.shape}: lmdb p95 median ${item.lmdb.median} us (band ${item.lmdb.p10}..${item.lmdb.p90}); postgres p95 median ${item.postgres.median} us (band ${item.postgres.p10}..${item.postgres.p90}); ${verdict}`,
      )
    }

    const ingest = ingestVerdict(ingestBands.lmdb, ingestBands.postgres)
    passed = passed && ingest === 'at or above 1.0x'
    lines.push(
      `ingest create: lmdb ${ingestBands.lmdb.median} ops/s (band ${ingestBands.lmdb.p10}..${ingestBands.lmdb.p90}); postgres ${ingestBands.postgres.median} ops/s (band ${ingestBands.postgres.p10}..${ingestBands.postgres.p90}); ${ingest}`,
    )
    lines.push(`bench-gate: ${passed ? 'PASS' : 'FAIL'}`)

    for (const line of lines) {
      console.error(line)
    }

    return passed ? 0 : 1
  } catch (error) {
    const detail = error instanceof Error ? error.message : String(error)
    console.error(`bench-gate: refused: ${detail.replace(/\s*\n\s*/g, ' ')}`)
    return 2
  }
}

if (require.main === module) {
  runBenchGate().then((code) => {
    process.exitCode = code
  })
}
