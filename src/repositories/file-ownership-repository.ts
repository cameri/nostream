import { prop } from 'ramda'

import { DatabaseClient, Pubkey } from '../@types/base'
import { DBFileOwnership, FileHash, FileOwnership } from '../@types/file-store'
import { IFileOwnershipRepository } from '../@types/repositories'
import { fromBuffer, toBuffer } from '../utils/transform'

const fromRow = (row: DBFileOwnership): FileOwnership => ({
  ownerPubkey: fromBuffer(row.owner_pubkey),
  sha256: fromBuffer(row.sha256),
  // A bigint column reaches the driver as a string.
  size: Number(row.size_bytes),
  contentType: row.content_type,
  createdAt: row.created_at,
})

export class FileOwnershipRepository implements IFileOwnershipRepository {
  public constructor(private readonly dbClient: DatabaseClient) {}

  public async add(file: Omit<FileOwnership, 'createdAt'>): Promise<boolean> {
    const inserted = await this.dbClient<DBFileOwnership>('nip96_files')
      .insert({
        owner_pubkey: toBuffer(file.ownerPubkey),
        sha256: toBuffer(file.sha256),
        size_bytes: file.size,
        content_type: file.contentType,
      })
      .onConflict(['owner_pubkey', 'sha256'])
      .ignore()
      .then(prop('rowCount') as () => number)

    return Number(inserted) > 0
  }

  public async find(ownerPubkey: Pubkey, sha256: FileHash): Promise<FileOwnership | undefined> {
    const row = await this.dbClient<DBFileOwnership>('nip96_files')
      .where({ owner_pubkey: toBuffer(ownerPubkey), sha256: toBuffer(sha256) })
      .first()

    return row ? fromRow(row) : undefined
  }

  public async remove(ownerPubkey: Pubkey, sha256: FileHash): Promise<boolean> {
    const removed = await this.dbClient('nip96_files')
      .where({ owner_pubkey: toBuffer(ownerPubkey), sha256: toBuffer(sha256) })
      .delete()

    return Number(removed) > 0
  }

  public async countOwners(sha256: FileHash): Promise<number> {
    const row = await this.dbClient('nip96_files')
      .where({ sha256: toBuffer(sha256) })
      .count({ count: '*' })
      .first()

    return Number(row?.count ?? 0)
  }

  public async usageOf(ownerPubkey: Pubkey): Promise<number> {
    const row = await this.dbClient('nip96_files')
      .where({ owner_pubkey: toBuffer(ownerPubkey) })
      .sum({ total: 'size_bytes' })
      .first()

    return Number(row?.total ?? 0)
  }
}
