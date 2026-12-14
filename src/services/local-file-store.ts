import { createHash, randomBytes } from 'crypto'
import { createReadStream, createWriteStream } from 'fs'
import { link, mkdir, rm, stat, unlink } from 'fs/promises'
import { dirname, join, resolve, sep } from 'path'
import { pipeline, Readable, Transform } from 'stream'
import { promisify } from 'util'

import { FileHash, IFileStore, StoredFile } from '../@types/file-store'

const pipe = promisify(pipeline)

const SHA256_PATTERN = /^[0-9a-f]{64}$/

export class FileTooLargeError extends Error {
  public constructor(public readonly maxBytes: number) {
    super(`file is larger than ${maxBytes} bytes`)
    this.name = 'FileTooLargeError'
  }
}

export class InvalidFileHashError extends Error {
  public constructor() {
    super('a file hash is 64 lowercase hexadecimal characters')
    this.name = 'InvalidFileHashError'
  }
}

/**
 * Files on the local disk, named by their SHA-256 and spread over two levels of directories (`ab/cd/abcd...`) so that
 * no directory grows without bound.
 */
export class LocalFileStore implements IFileStore {
  private readonly root: string

  public constructor(directory: string) {
    this.root = resolve(directory)
  }

  public async put(source: Readable | Buffer, options: { maxBytes: number }): Promise<StoredFile> {
    const temporaryDirectory = join(this.root, '.tmp')
    await mkdir(temporaryDirectory, { recursive: true })
    const temporaryPath = join(temporaryDirectory, randomBytes(16).toString('hex'))

    const hash = createHash('sha256')
    let size = 0
    const measure = new Transform({
      transform(chunk: Buffer, _encoding, callback) {
        size += chunk.length
        if (size > options.maxBytes) {
          callback(new FileTooLargeError(options.maxBytes))
          return
        }
        hash.update(chunk)
        callback(null, chunk)
      },
    })

    try {
      await pipe(Buffer.isBuffer(source) ? Readable.from([source]) : source, measure, createWriteStream(temporaryPath))

      const sha256 = hash.digest('hex')
      const path = this.pathOf(sha256)

      await mkdir(dirname(path), { recursive: true })

      // A hard link fails when the name is taken, where a rename would silently replace it. That makes the
      // publication atomic, so of two identical uploads at the same time only one is reported as new.
      try {
        await link(temporaryPath, path)
      } catch (error: any) {
        if (error?.code === 'EEXIST') {
          return { sha256, size, created: false }
        }

        throw error
      }

      return { sha256, size, created: true }
    } finally {
      // The temporary name is removed whether the file was published or already there.
      await rm(temporaryPath, { force: true })
    }
  }

  public async get(sha256: FileHash): Promise<Readable | undefined> {
    const path = this.pathOf(sha256)
    if (!(await this.isStoredAt(path))) {
      return undefined
    }

    return createReadStream(path)
  }

  public async exists(sha256: FileHash): Promise<boolean> {
    return this.isStoredAt(this.pathOf(sha256))
  }

  public async delete(sha256: FileHash): Promise<boolean> {
    try {
      await unlink(this.pathOf(sha256))

      return true
    } catch (error: any) {
      if (error?.code === 'ENOENT') {
        return false
      }

      throw error
    }
  }

  // The name is the only input that reaches the disk, and it can only be 64 hexadecimal characters, so no path that
  // leaves the directory can be built from it. The prefix check is a second guard.
  private pathOf(sha256: FileHash): string {
    if (typeof sha256 !== 'string' || !SHA256_PATTERN.test(sha256)) {
      throw new InvalidFileHashError()
    }

    const path = join(this.root, sha256.slice(0, 2), sha256.slice(2, 4), sha256)
    const prefix = this.root.endsWith(sep) ? this.root : this.root + sep
    if (!path.startsWith(prefix)) {
      throw new InvalidFileHashError()
    }

    return path
  }

  private async isStoredAt(path: string): Promise<boolean> {
    try {
      return (await stat(path)).isFile()
    } catch (error: any) {
      if (error?.code === 'ENOENT') {
        return false
      }

      throw error
    }
  }
}
