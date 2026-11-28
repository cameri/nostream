import { addAbortSignal, PassThrough, Readable } from 'stream'

/** The part of pg-query-stream's `QueryStream` that says how far its cursor has got. */
type QuerySource = Readable & { cursor?: { state?: string } }

/** States in which pg-cursor's `close()` closes the portal cleanly. */
const CLOSEABLE_CURSOR_STATES = new Set(['idle', 'done', 'error'])

/** How often a pending close looks at the cursor again. */
const CURSOR_POLL_MS = 5

/**
 * Runs `fn` once closing the cursor `source` reads from is safe.
 *
 * - `initialized`: pg queued the query behind a connection that is still closing the previous
 *   cursor. Closing now is a no-op and pg submits the query anyway, so its portal stays open and
 *   the connection never runs another query.
 * - `submitted` / `busy`: a fetch is in flight. Closing now lets pg-cursor's own read run after
 *   the close and desynchronise the connection's protocol state.
 *
 * pg-cursor emits nothing when it goes idle, and a paused stream emits no 'data', so the state
 * is looked at again every few milliseconds; a fetch in flight settles in about one round trip.
 */
const whenCursorCanClose = (source: QuerySource | undefined, fn: () => void): void => {
  const check = () => {
    const state = source?.cursor?.state
    if (!source || source.destroyed || state === undefined || CLOSEABLE_CURSOR_STATES.has(state)) {
      fn()
      return
    }
    setTimeout(check, CURSOR_POLL_MS).unref()
  }
  check()
}

/**
 * Wraps a knex `.stream()` so that aborting the read cannot strand its pooled connection
 * (#1243).
 *
 * knex returns that stream before it holds a connection. When the connection arrives it hands
 * pg a query stream and pipes it in; destroying knex's stream releases the connection to the
 * pool and destroys that query stream. Two windows make that unsafe:
 *
 * - before knex holds a connection, the release throws (`releaseConnection(undefined)`) and the
 *   connection the pool hands out afterwards runs the query into the closed stream for good;
 * - before pg has submitted the query (it queues behind a connection that is still closing the
 *   previous cursor), closing the cursor is a no-op, so pg submits it afterwards and its portal
 *   sits open, the backend `active` in `ClientRead`, while the pool hands the connection to the
 *   next query, which queues behind it forever.
 *
 * The wrapper is what the caller pipes and aborts; it ends or fails with the query as before.
 * knex's stream is destroyed only once its query is piped in and its cursor can close. Wrap the stream in
 * the same tick as `.stream()`, before knex can have piped into it.
 */
export const abortableQueryStream = (query: Readable, signal: AbortSignal): Readable => {
  let attached = false
  let source: QuerySource | undefined
  let sourceEnded = false
  query.once('pipe', (piped: QuerySource) => {
    attached = true
    source = piped
    piped.once('end', () => {
      sourceEnded = true
    })
    piped.once('close', () => {
      sourceEnded = true
    })
  })

  const output = new PassThrough({ objectMode: true })

  const destroyQuery = () =>
    whenCursorCanClose(source, () => {
      // knex releases the connection twice over a query's life: from `ensureConnection`'s finally
      // when the query stream ends, and from its own stream's 'close'. Destroying a stream whose
      // query already ended fires that 'close' a second time, and tarn matches a release by
      // resource identity, so the connection can be freed again after the pool has handed it to
      // another request — two requests then share one client. Only destroy a query that is still
      // running, so the connection is released by the path that owns it.
      if (query.destroyed || query.readableEnded || sourceEnded) {
        return
      }
      query.destroy()
    })

  const release = () => {
    if (query.destroyed || query.readableEnded) {
      return
    }
    query.unpipe(output)
    if (attached) {
      destroyQuery()
    } else {
      query.once('pipe', () => process.nextTick(destroyQuery))
    }
  }

  query.on('error', (error) => output.destroy(error))
  output.once('close', release)
  query.pipe(output)

  return addAbortSignal(signal, output)
}
