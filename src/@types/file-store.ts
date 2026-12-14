import { Readable } from 'stream'

import { Pubkey } from './base'

/** Hex SHA-256 of a file's bytes. It is the file's name in a store. */
export type FileHash = string

export interface StoredFile {
  sha256: FileHash
  size: number
  /** False when the same bytes were already in the store, so nothing new was written. */
  created: boolean
}

export interface IFileStore {
  /**
   * Stores the bytes under their SHA-256. A file stored twice is kept once. Rejects with `FileTooLargeError`, and
   * leaves nothing behind, as soon as the bytes pass `maxBytes`.
   */
  put(source: Readable | Buffer, options: { maxBytes: number }): Promise<StoredFile>
  /** The bytes of a file, or `undefined` when the store does not hold it. */
  get(sha256: FileHash): Promise<Readable | undefined>
  /** Whether the file is stored. */
  exists(sha256: FileHash): Promise<boolean>
  /** Removes the file. Resolves with whether there was one. */
  delete(sha256: FileHash): Promise<boolean>
}

export interface FileOwnership {
  ownerPubkey: Pubkey
  sha256: FileHash
  size: number
  contentType: string
  createdAt: Date
}

export interface DBFileOwnership {
  owner_pubkey: Buffer
  sha256: Buffer
  size_bytes: string | number
  content_type: string
  created_at: Date
}
