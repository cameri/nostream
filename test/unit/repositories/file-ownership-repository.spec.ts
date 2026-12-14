import { expect } from 'chai'

import { FileOwnershipRepository } from '../../../src/repositories/file-ownership-repository'
import { createRecordingKnex } from './recording-knex'

const owner = 'a'.repeat(64)
const hash = 'b'.repeat(64)
const now = new Date('2026-12-14T12:00:00.000Z')

describe('FileOwnershipRepository', () => {
  it('records an owner, and says whether it was new', async () => {
    const recording = createRecordingKnex()
    const repository = new FileOwnershipRepository(recording.db)
    recording.respondWith(1, 0)

    const file = { ownerPubkey: owner, sha256: hash, size: 12, contentType: 'image/png' }

    expect(await repository.add(file)).to.equal(true)
    expect(await repository.add(file)).to.equal(false)
    expect(recording.queries[0].sql).to.equal(
      'insert into "nip96_files" ("content_type", "owner_pubkey", "sha256", "size_bytes") values ($1, $2, $3, $4) on conflict ("owner_pubkey", "sha256") do nothing',
    )
  })

  it('maps a stored file back to the domain shape, the bigint size included', async () => {
    const recording = createRecordingKnex()
    const repository = new FileOwnershipRepository(recording.db)
    recording.respondWith([
      {
        owner_pubkey: Buffer.from(owner, 'hex'),
        sha256: Buffer.from(hash, 'hex'),
        size_bytes: '4294967296',
        content_type: 'video/mp4',
        created_at: now,
      },
    ])

    expect(await repository.find(owner, hash)).to.deep.equal({
      ownerPubkey: owner,
      sha256: hash,
      size: 4294967296,
      contentType: 'video/mp4',
      createdAt: now,
    })
    expect(recording.queries[0].sql).to.equal(
      'select * from "nip96_files" where "owner_pubkey" = $1 and "sha256" = $2 limit $3',
    )
  })

  it('finds nothing for a file the pubkey does not own', async () => {
    const recording = createRecordingKnex()
    const repository = new FileOwnershipRepository(recording.db)
    recording.respondWith([])

    expect(await repository.find(owner, hash)).to.equal(undefined)
  })

  it('removes only the row of that owner and file, and says whether there was one', async () => {
    const recording = createRecordingKnex()
    const repository = new FileOwnershipRepository(recording.db)
    recording.respondWith(1, 0)

    expect(await repository.remove(owner, hash)).to.equal(true)
    expect(await repository.remove(owner, hash)).to.equal(false)
    expect(recording.queries[0].sql).to.equal('delete from "nip96_files" where "owner_pubkey" = $1 and "sha256" = $2')
  })

  it('counts the owners of a file', async () => {
    const recording = createRecordingKnex()
    const repository = new FileOwnershipRepository(recording.db)
    recording.respondWith([{ count: '2' }])

    expect(await repository.countOwners(hash)).to.equal(2)
    expect(recording.queries[0].sql).to.equal(
      'select count(*) as "count" from "nip96_files" where "sha256" = $1 limit $2',
    )
  })

  it('sums the bytes a pubkey owns, and none for a pubkey with no files', async () => {
    const recording = createRecordingKnex()
    const repository = new FileOwnershipRepository(recording.db)
    recording.respondWith([{ total: '1500' }], [{ total: null }])

    expect(await repository.usageOf(owner)).to.equal(1500)
    expect(await repository.usageOf(owner)).to.equal(0)
    expect(recording.queries[0].sql).to.equal(
      'select sum("size_bytes") as "total" from "nip96_files" where "owner_pubkey" = $1 limit $2',
    )
  })
})
