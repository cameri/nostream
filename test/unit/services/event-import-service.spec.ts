import { join } from 'path'

import fs from 'fs'
import os from 'os'
import { Readable } from 'stream'

import {
  createEventBatchPersister,
  EventImportLineError,
  EventImportService,
  EventImportStats,
  RecordSizeLimitExceededError,
} from '../../../src/services/event-import-service'
import { EventDeduplicationMetadataKey, EventKinds, EventTags } from '../../../src/constants/base'
import { Event } from '../../../src/@types/event'
import { expect } from 'chai'
import { getEvents } from '../data/events'

describe('EventImportService', () => {
  const tmpDirs: string[] = []

  const createJsonlFile = (lines: string[]): string => {
    const tmpDir = fs.mkdtempSync(join(os.tmpdir(), 'nostream-import-'))
    tmpDirs.push(tmpDir)

    const filePath = join(tmpDir, 'events.jsonl')

    fs.writeFileSync(filePath, lines.join('\n'), {
      encoding: 'utf-8',
    })

    return filePath
  }

  const createJsonArrayFile = (value: unknown): string => {
    const tmpDir = fs.mkdtempSync(join(os.tmpdir(), 'nostream-import-array-'))
    tmpDirs.push(tmpDir)

    const filePath = join(tmpDir, 'events.json')
    fs.writeFileSync(filePath, JSON.stringify(value), {
      encoding: 'utf-8',
    })

    return filePath
  }

  afterEach(() => {
    for (const tmpDir of tmpDirs.splice(0)) {
      fs.rmSync(tmpDir, {
        force: true,
        recursive: true,
      })
    }
  })

  it('imports valid events in batches and tracks skipped duplicates', async () => {
    const [event] = getEvents()
    const filePath = createJsonlFile([JSON.stringify(event), JSON.stringify(event), JSON.stringify(event)])

    const batchCalls: Event[][] = []
    const persistBatch = async (events: Event[]): Promise<number> => {
      batchCalls.push([...events])

      if (batchCalls.length === 1) {
        return 2
      }

      return 0
    }

    const progressUpdates: EventImportStats[] = []

    const importer = new EventImportService(persistBatch)

    const stats = await importer.importFromJsonl(filePath, {
      batchSize: 2,
      onProgress: (progress) => {
        progressUpdates.push(progress)
      },
    })

    expect(stats).to.deep.equal({
      errors: 0,
      inserted: 2,
      processed: 3,
      skipped: 1,
    })

    expect(batchCalls.length).to.equal(2)

    const [firstBatch, secondBatch] = batchCalls

    expect(firstBatch.map(({ id }) => id)).to.deep.equal([event.id, event.id])
    expect(secondBatch.map(({ id }) => id)).to.deep.equal([event.id])

    expect(progressUpdates.length).to.equal(2)

    const finalProgress = progressUpdates[progressUpdates.length - 1]

    expect(finalProgress).to.deep.equal(stats)
  })

  it('imports valid events from a readable stream', async () => {
    const [event] = getEvents()

    const persistBatch = async (events: Event[]): Promise<number> => {
      return events.length
    }

    const importer = new EventImportService(persistBatch)
    const input = Readable.from([`${JSON.stringify(event)}\n`])

    const stats = await importer.importFromReadable(input)

    expect(stats).to.deep.equal({
      errors: 0,
      inserted: 1,
      processed: 1,
      skipped: 0,
    })
  })

  it('imports valid events from JSON array in batches and tracks skipped duplicates', async () => {
    const [event] = getEvents()
    const filePath = createJsonArrayFile([event, event, event])

    const batchCalls: Event[][] = []
    const persistBatch = async (events: Event[]): Promise<number> => {
      batchCalls.push([...events])

      if (batchCalls.length === 1) {
        return 2
      }

      return 0
    }

    const progressUpdates: EventImportStats[] = []

    const importer = new EventImportService(persistBatch)

    const stats = await importer.importFromJsonArray(filePath, {
      batchSize: 2,
      onProgress: (progress) => {
        progressUpdates.push(progress)
      },
    })

    expect(stats).to.deep.equal({
      errors: 0,
      inserted: 2,
      processed: 3,
      skipped: 1,
    })

    expect(batchCalls.length).to.equal(2)
    expect(progressUpdates.length).to.equal(2)
    expect(progressUpdates[progressUpdates.length - 1]).to.deep.equal(stats)
  })

  it('aborts and destroys the stream with RecordSizeLimitExceededError when a single record exceeds maxRecordBytes', async () => {
    const hugeLine = '{"content":"' + 'a'.repeat(300) + '"}'
    const stream = Readable.from([hugeLine])

    const importer = new EventImportService(async () => 0)

    let errorThrown: unknown
    try {
      await importer.importFromReadable(stream, { maxRecordBytes: 100 })
    } catch (error) {
      errorThrown = error
    }

    expect(errorThrown).to.be.instanceOf(RecordSizeLimitExceededError)
    const limitError = errorThrown as RecordSizeLimitExceededError
    expect(limitError.limit).to.equal(100)
    expect(limitError.recordNumber).to.equal(1)
    expect(stream.destroyed).to.be.true
  })

  it('successfully imports normal records when all are within maxRecordBytes limit', async () => {
    const [event] = getEvents()
    const jsonlContent = `${JSON.stringify(event)}\n${JSON.stringify(event)}\n`
    const stream = Readable.from([jsonlContent])

    const importer = new EventImportService(async (events) => events.length)

    const stats = await importer.importFromReadable(stream, { maxRecordBytes: 1024 * 1024 })
    expect(stats.inserted).to.equal(2)
    expect(stats.errors).to.equal(0)
  })

  it('does not count CRLF carriage return toward the byte limit', async () => {
    const [event] = getEvents()
    const eventJson = JSON.stringify(event)
    // Stream with CRLF \r\n line ending
    const stream = Readable.from([`${eventJson}\r\n`])

    const importer = new EventImportService(async (events) => events.length)

    // Limit set to exact length of JSON payload (excluding \r\n)
    const stats = await importer.importFromReadable(stream, { maxRecordBytes: Buffer.byteLength(eventJson) })
    expect(stats.inserted).to.equal(1)
    expect(stats.errors).to.equal(0)
  })

  it('counts malformed and invalid events as errors and keeps importing', async () => {
    const [event] = getEvents()

    const invalidIdEvent: Event = {
      ...event,
      content: `${event.content} changed`,
    }

    const invalidSignatureEvent: Event = {
      ...event,
      sig: 'f'.repeat(128),
    }

    const filePath = createJsonlFile([
      JSON.stringify(event),
      '{not-json}',
      JSON.stringify(invalidIdEvent),
      JSON.stringify(invalidSignatureEvent),
    ])

    const batchCalls: Event[][] = []
    const persistBatch = async (events: Event[]): Promise<number> => {
      batchCalls.push([...events])

      return 1
    }

    const lineErrors: EventImportLineError[] = []

    const importer = new EventImportService(persistBatch)

    const stats = await importer.importFromJsonl(filePath, {
      batchSize: 10,
      onLineError: (lineError) => {
        lineErrors.push(lineError)
      },
    })

    expect(stats).to.deep.equal({
      errors: 3,
      inserted: 1,
      processed: 4,
      skipped: 0,
    })

    expect(batchCalls.length).to.equal(1)
    expect(batchCalls[0].length).to.equal(1)
    expect(lineErrors.length).to.equal(3)
  })

  it('counts malformed and invalid events in JSON array as errors and keeps importing', async () => {
    const [event] = getEvents()

    const invalidIdEvent: Event = {
      ...event,
      content: `${event.content} changed`,
    }

    const invalidSignatureEvent: Event = {
      ...event,
      sig: 'f'.repeat(128),
    }

    const filePath = createJsonArrayFile([event, 'not-an-event', invalidIdEvent, invalidSignatureEvent])

    const batchCalls: Event[][] = []
    const persistBatch = async (events: Event[]): Promise<number> => {
      batchCalls.push([...events])
      return 1
    }

    const lineErrors: EventImportLineError[] = []

    const importer = new EventImportService(persistBatch)

    const stats = await importer.importFromJsonArray(filePath, {
      batchSize: 10,
      onLineError: (lineError) => {
        lineErrors.push(lineError)
      },
    })

    expect(stats).to.deep.equal({
      errors: 3,
      inserted: 1,
      processed: 4,
      skipped: 0,
    })
    expect(batchCalls.length).to.equal(1)
    expect(batchCalls[0].length).to.equal(1)
    expect(lineErrors.length).to.equal(3)
    expect(lineErrors.map((item) => item.lineNumber)).to.deep.equal([2, 3, 4])
  })

  it('rejects when persistence returns an invalid insert count', async () => {
    const [event] = getEvents()
    const filePath = createJsonlFile([JSON.stringify(event)])

    const persistBatch = async (): Promise<number> => 2

    const importer = new EventImportService(persistBatch)

    try {
      await importer.importFromJsonl(filePath)
      expect.fail('Expected import to reject when persistence returns invalid insert count')
    } catch (error) {
      expect((error as Error).message).to.include('Invalid insert count')
    }
  })

  it('rejects JSON array import when persistence returns an invalid insert count', async () => {
    const [event] = getEvents()
    const filePath = createJsonArrayFile([event])

    const persistBatch = async (): Promise<number> => 2

    const importer = new EventImportService(persistBatch)

    try {
      await importer.importFromJsonArray(filePath)
      expect.fail('Expected import to reject when persistence returns invalid insert count')
    } catch (error) {
      expect((error as Error).message).to.include('Invalid insert count')
    }
  })

  it('propagates persistence failures as import failures', async () => {
    const [event] = getEvents()
    const filePath = createJsonlFile([JSON.stringify(event)])

    const persistBatch = async (): Promise<number> => {
      throw new Error('database unavailable')
    }

    const lineErrors: EventImportLineError[] = []

    const importer = new EventImportService(persistBatch)

    try {
      await importer.importFromJsonl(filePath, {
        onLineError: (lineError) => {
          lineErrors.push(lineError)
        },
      })
      expect.fail('Expected import to reject when persistence fails')
    } catch (error) {
      expect((error as Error).message).to.equal('database unavailable')
      expect(lineErrors.length).to.equal(0)
    }
  })

  it('propagates persistence failures as JSON array import failures', async () => {
    const [event] = getEvents()
    const filePath = createJsonArrayFile([event])

    const persistBatch = async (): Promise<number> => {
      throw new Error('database unavailable')
    }

    const lineErrors: EventImportLineError[] = []

    const importer = new EventImportService(persistBatch)

    try {
      await importer.importFromJsonArray(filePath, {
        onLineError: (lineError) => {
          lineErrors.push(lineError)
        },
      })
      expect.fail('Expected import to reject when persistence fails')
    } catch (error) {
      expect((error as Error).message).to.equal('database unavailable')
      expect(lineErrors.length).to.equal(0)
    }
  })

  it('fails fast for malformed top-level JSON in JSON array mode', async () => {
    const tmpDir = fs.mkdtempSync(join(os.tmpdir(), 'nostream-import-array-malformed-'))
    tmpDirs.push(tmpDir)
    const filePath = join(tmpDir, 'events.json')
    fs.writeFileSync(filePath, '{"broken":', 'utf-8')

    const importer = new EventImportService(async () => 0)

    try {
      await importer.importFromJsonArray(filePath)
      expect.fail('Expected malformed top-level JSON to fail')
    } catch (error) {
      expect((error as Error).message).to.include('Invalid JSON array input:')
    }
  })

  it('fails fast for non-array top-level JSON in JSON array mode', async () => {
    const filePath = createJsonArrayFile({ foo: 'bar' })

    const importer = new EventImportService(async () => 0)

    try {
      await importer.importFromJsonArray(filePath)
      expect.fail('Expected non-array top-level JSON to fail')
    } catch (error) {
      expect((error as Error).message).to.include('Invalid JSON array input:')
    }
  })

  it('normalizes parameterized replaceable deduplication to first d tag value', async () => {
    const parameterizedEvent: Event = {
      id: 'a'.repeat(64),
      pubkey: 'b'.repeat(64),
      created_at: 1,
      kind: EventKinds.PARAMETERIZED_REPLACEABLE_FIRST,
      tags: [[EventTags.Deduplication, 'one', 'two']],
      content: 'hello',
      sig: 'c'.repeat(128),
    }

    let upsertedEvents: Event[] = []

    const eventRepository = {
      create: async () => 0,
      createMany: async () => 0,
      upsert: async () => 0,
      upsertMany: async (events: Event[]) => {
        upsertedEvents = events
        return events.length
      },
      deleteByPubkeyAndIds: async () => 0,
    } as any

    const persistBatch = createEventBatchPersister(eventRepository)
    const inserted = await persistBatch([parameterizedEvent])

    expect(inserted).to.equal(1)
    expect(upsertedEvents).to.have.length(1)
    expect((upsertedEvents[0] as any)[EventDeduplicationMetadataKey]).to.deep.equal(['one'])
  })
})
