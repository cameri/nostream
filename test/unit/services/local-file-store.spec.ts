import { expect } from 'chai'
import { createHash } from 'crypto'
import { mkdtempSync, readdirSync, readFileSync, rmSync } from 'fs'
import { tmpdir } from 'os'
import { join } from 'path'
import { Readable } from 'stream'

import { FileTooLargeError, InvalidFileHashError, LocalFileStore } from '../../../src/services/local-file-store'

const sha256 = (data: Buffer | string) => createHash('sha256').update(data).digest('hex')

const read = async (stream: Readable): Promise<Buffer> => {
  const chunks: Buffer[] = []
  for await (const chunk of stream) {
    chunks.push(Buffer.from(chunk))
  }

  return Buffer.concat(chunks)
}

const filesUnder = (directory: string): string[] =>
  readdirSync(directory, { withFileTypes: true }).flatMap((entry) =>
    entry.isDirectory() ? filesUnder(join(directory, entry.name)) : [join(directory, entry.name)],
  )

describe('LocalFileStore', () => {
  let directory: string
  let store: LocalFileStore

  beforeEach(() => {
    directory = mkdtempSync(join(tmpdir(), 'nostream-files-'))
    store = new LocalFileStore(directory)
  })

  afterEach(() => {
    rmSync(directory, { recursive: true, force: true })
  })

  it('stores bytes under their SHA-256 and reads them back', async () => {
    const stored = await store.put(Buffer.from('hello'), { maxBytes: 100 })

    expect(stored).to.deep.equal({ sha256: sha256('hello'), size: 5, created: true })
    expect(await store.exists(stored.sha256)).to.equal(true)
    expect((await read((await store.get(stored.sha256)) as Readable)).toString()).to.equal('hello')
    expect(filesUnder(directory)).to.deep.equal([
      join(directory, stored.sha256.slice(0, 2), stored.sha256.slice(2, 4), stored.sha256),
    ])
  })

  it('stores a stream the same way as a buffer', async () => {
    const stored = await store.put(Readable.from([Buffer.from('hel'), Buffer.from('lo')]), { maxBytes: 100 })

    expect(stored.sha256).to.equal(sha256('hello'))
    expect(stored.size).to.equal(5)
  })

  it('keeps a file uploaded twice once', async () => {
    await store.put(Buffer.from('hello'), { maxBytes: 100 })
    const again = await store.put(Buffer.from('hello'), { maxBytes: 100 })

    expect(again.created).to.equal(false)
    expect(filesUnder(directory)).to.have.length(1)
  })

  it('reports only one of several identical uploads at the same time as new', async () => {
    const results = await Promise.all(
      Array.from({ length: 8 }, () => store.put(Buffer.from('hello'), { maxBytes: 100 })),
    )

    expect(results.filter((result) => result.created)).to.have.length(1)
    expect(filesUnder(directory)).to.have.length(1)
  })

  it('works when the directory ends in a separator', async () => {
    const withSeparator = new LocalFileStore(`${directory}/`)
    const stored = await withSeparator.put(Buffer.from('hello'), { maxBytes: 100 })

    expect(await withSeparator.exists(stored.sha256)).to.equal(true)
  })

  it('accepts a file of exactly the largest size', async () => {
    const stored = await store.put(Buffer.alloc(10, 1), { maxBytes: 10 })

    expect(stored.size).to.equal(10)
  })

  it('refuses a file past the largest size and leaves nothing behind', async () => {
    let error: unknown
    try {
      await store.put(Readable.from([Buffer.alloc(6), Buffer.alloc(6)]), { maxBytes: 10 })
    } catch (caught) {
      error = caught
    }

    expect(error).to.be.instanceOf(FileTooLargeError)
    expect(filesUnder(directory)).to.deep.equal([])
  })

  it('says it holds nothing for a hash it has not stored', async () => {
    const hash = sha256('missing')

    expect(await store.exists(hash)).to.equal(false)
    expect(await store.get(hash)).to.equal(undefined)
    expect(await store.delete(hash)).to.equal(false)
  })

  it('deletes a stored file, once', async () => {
    const { sha256: hash } = await store.put(Buffer.from('hello'), { maxBytes: 100 })

    expect(await store.delete(hash)).to.equal(true)
    expect(await store.exists(hash)).to.equal(false)
    expect(await store.delete(hash)).to.equal(false)
  })

  it('refuses a name that is not a SHA-256, so no path can leave its directory', async () => {
    const names = [
      '../../etc/passwd',
      `../${sha256('x')}`,
      sha256('x').toUpperCase(),
      sha256('x').slice(1),
      `${sha256('x')}/..`,
      '',
    ]

    for (const name of names) {
      for (const call of [() => store.get(name), () => store.exists(name), () => store.delete(name)]) {
        let error: unknown
        try {
          await call()
        } catch (caught) {
          error = caught
        }
        expect(error, name).to.be.instanceOf(InvalidFileHashError)
      }
    }
  })

  it('does not see a file that another store holds', async () => {
    const outside = mkdtempSync(join(tmpdir(), 'nostream-outside-'))
    try {
      const other = new LocalFileStore(outside)
      const { sha256: hash } = await other.put(Buffer.from('secret'), { maxBytes: 100 })

      expect(await store.exists(hash)).to.equal(false)
      expect(readFileSync(join(outside, hash.slice(0, 2), hash.slice(2, 4), hash)).toString()).to.equal('secret')
    } finally {
      rmSync(outside, { recursive: true, force: true })
    }
  })
})
