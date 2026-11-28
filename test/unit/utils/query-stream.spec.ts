import * as chai from 'chai'
import chaiAsPromised from 'chai-as-promised'
import { PassThrough, Readable, Transform, Writable } from 'stream'
import { pipeline } from 'stream/promises'

import { abortableQueryStream } from '../../../src/utils/query-stream'

chai.use(chaiAsPromised)

const { expect } = chai

/**
 * The parts of knex 3.2.9's `Runner#stream` (lib/execution/runner.js) this module relies on:
 * the stream is returned before the pool hands out a connection, its 'close' handler releases
 * `this.connection`, and `releaseConnection(undefined)` throws. When the connection arrives the
 * dialect pipes its query stream in, and a destroyed output destroys that source.
 */
const fakeKnexStream = () => {
  const state: { connection?: object; released: number; sourceDestroyed: boolean } = {
    released: 0,
    sourceDestroyed: false,
  }
  const stream = new Transform({
    objectMode: true,
    transform: (chunk, _encoding, callback) => callback(null, chunk),
  })
  stream.on('close', () => {
    if (!state.connection) {
      throw new TypeError("Cannot read properties of undefined (reading '__knexUid')")
    }
    state.released += 1
  })
  stream.on('pipe', (source: Readable) => {
    const clean = () => {
      if (!source.closed) {
        source.destroy()
      }
    }
    if (stream.closed) {
      clean()
    } else {
      stream.on('close', clean)
    }
  })

  const attach = (cursorState?: string) => {
    state.connection = {}
    const source = new PassThrough({ objectMode: true }) as PassThrough & { cursor?: { state?: string } }
    if (cursorState) {
      source.cursor = { state: cursorState }
    }
    source.once('close', () => {
      state.sourceDestroyed = true
    })
    source.pipe(stream)
    return source
  }

  return { stream, attach, state }
}

const drain = () =>
  new Writable({
    objectMode: true,
    write(_chunk, _encoding, callback) {
      callback()
    },
  })

const tick = () => new Promise((resolve) => setImmediate(resolve))

describe('abortableQueryStream', () => {
  it('does not destroy the query stream before knex has a connection, so the release cannot throw', async () => {
    const { stream, attach, state } = fakeKnexStream()
    const controller = new AbortController()

    const done = pipeline(abortableQueryStream(stream, controller.signal), drain())
    controller.abort()

    await expect(done).to.eventually.be.rejected.and.have.property('name', 'AbortError')
    await tick()
    expect(stream.destroyed).to.equal(false)

    attach()
    await tick()

    expect(stream.destroyed).to.equal(true)
    expect(state.released).to.equal(1)
    expect(state.sourceDestroyed).to.equal(true)
  })

  it('destroys the query stream at once when aborted mid-stream', async () => {
    const { stream, attach, state } = fakeKnexStream()
    const controller = new AbortController()

    const done = pipeline(abortableQueryStream(stream, controller.signal), drain())
    const source = attach()
    source.write({ id: 1 })
    await tick()
    controller.abort()

    await expect(done).to.eventually.be.rejected.and.have.property('name', 'AbortError')
    await tick()
    expect(state.released).to.equal(1)
    expect(state.sourceDestroyed).to.equal(true)
  })

  it('passes rows through and leaves a finished query alone', async () => {
    const { stream, attach, state } = fakeKnexStream()
    const rows: unknown[] = []

    const done = pipeline(
      abortableQueryStream(stream, new AbortController().signal),
      new Writable({
        objectMode: true,
        write(row, _encoding, callback) {
          rows.push(row)
          callback()
        },
      }),
    )
    const source = attach()
    source.write({ id: 1 })
    source.write({ id: 2 })
    source.end()

    await done
    expect(rows).to.deep.equal([{ id: 1 }, { id: 2 }])
    await tick()
    expect(state.released).to.equal(1)
  })

  it('fails the pipeline when the query stream errors', async () => {
    const { stream } = fakeKnexStream()
    const error = new Error('Knex: Timeout acquiring a connection. The pool is probably full.')

    const done = pipeline(abortableQueryStream(stream, new AbortController().signal), drain())
    stream.emit('error', error)

    await expect(done).to.eventually.be.rejectedWith(error)
  })

  it('releases the query stream when a later stage fails', async () => {
    const { stream, attach, state } = fakeKnexStream()

    const done = pipeline(
      abortableQueryStream(stream, new AbortController().signal),
      new Writable({
        objectMode: true,
        write(_row, _encoding, callback) {
          callback(new Error('send failed'))
        },
      }),
    )
    const source = attach()
    source.write({ id: 1 })

    await expect(done).to.eventually.be.rejectedWith('send failed')
    await tick()
    expect(state.released).to.equal(1)
    expect(state.sourceDestroyed).to.equal(true)
  })

  it('does not release the connection again when the query ends while the abort waits for its cursor', async () => {
    const { stream, attach, state } = fakeKnexStream()
    const controller = new AbortController()

    const done = pipeline(abortableQueryStream(stream, controller.signal), drain())
    const source = attach('busy')
    // knex releases from `ensureConnection`'s finally too, when the query stream ends.
    const releaseFromFinally = () => {
      state.released += 1
    }
    source.once('end', releaseFromFinally)

    controller.abort()
    await expect(done).to.eventually.be.rejected.and.have.property('name', 'AbortError')
    await tick()

    // The query ends by itself before the poll that waits for the cursor fires: the connection is
    // already back in the pool, so a destroy now would release it a second time, and tarn matches
    // a release by identity — a connection it has since handed to another request would be freed
    // under that request.
    source.cursor = { state: 'done' }
    source.emit('end')
    await new Promise((resolve) => setTimeout(resolve, 30))

    expect(state.released).to.equal(1)
    expect(stream.destroyed).to.equal(false)
  })

  it('is already aborted when handed an aborted signal, without touching an unattached query', async () => {
    const { stream, attach, state } = fakeKnexStream()
    const controller = new AbortController()
    controller.abort()

    const done = pipeline(abortableQueryStream(stream, controller.signal), drain())

    await expect(done).to.eventually.be.rejected.and.have.property('name', 'AbortError')
    expect(stream.destroyed).to.equal(false)
    attach()
    await tick()
    expect(state.released).to.equal(1)
  })

  for (const cursorState of ['initialized', 'submitted', 'busy']) {
    it(`waits for a cursor that is ${cursorState} to settle before destroying the query stream`, async () => {
      const { stream, attach, state } = fakeKnexStream()
      const controller = new AbortController()

      const done = pipeline(abortableQueryStream(stream, controller.signal), drain())
      const source = attach(cursorState)
      controller.abort()

      await expect(done).to.eventually.be.rejected.and.have.property('name', 'AbortError')
      await new Promise((resolve) => setTimeout(resolve, 20))
      expect(stream.destroyed).to.equal(false)
      expect(state.released).to.equal(0)

      source.cursor = { state: 'idle' }
      await new Promise((resolve) => setTimeout(resolve, 20))

      expect(state.released).to.equal(1)
      expect(state.sourceDestroyed).to.equal(true)
    })
  }

  it('destroys the query stream at once when its cursor is idle', async () => {
    const { stream, attach, state } = fakeKnexStream()
    const controller = new AbortController()

    const done = pipeline(abortableQueryStream(stream, controller.signal), drain())
    attach('idle')
    controller.abort()

    await expect(done).to.eventually.be.rejected
    await tick()
    expect(state.released).to.equal(1)
  })
})
