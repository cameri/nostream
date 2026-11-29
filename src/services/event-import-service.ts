import { Transform, TransformCallback } from 'stream'
import fs from 'fs'
import readline from 'readline'

const streamArrayModule = require('stream-json/streamers/stream-array.js') as {
  default: { withParserAsStream: () => NodeJS.ReadWriteStream }
}
const streamArray = streamArrayModule.default

import {
  getEventExpiration,
  isDeleteEvent,
  isEphemeralEvent,
  isEventIdValid,
  isEventSignatureValid,
  isParameterizedReplaceableEvent,
  isReplaceableEvent,
} from '../utils/event'
import { attemptValidation } from '../utils/validation'

import { EventDeduplicationMetadataKey, EventExpirationTimeMetadataKey, EventTags } from '../constants/base'
import { Event } from '../@types/event'
import { eventSchema } from '../schemas/event-schema'
import { IEventRepository } from '../@types/repositories'

type EventWithImportMetadata = Event & {
  [EventDeduplicationMetadataKey]?: string[]
  [EventExpirationTimeMetadataKey]?: number
}

const enrichEventMetadata = (event: Event): Event => {
  let enriched: EventWithImportMetadata = event

  const expiration = getEventExpiration(event)
  if (expiration) {
    enriched = { ...enriched, [EventExpirationTimeMetadataKey]: expiration }
  }

  if (isParameterizedReplaceableEvent(event)) {
    const [, deduplication] = event.tags.find((tag) => tag.length >= 2 && tag[0] === EventTags.Deduplication) ?? [
      null,
      '',
    ]
    enriched = { ...enriched, [EventDeduplicationMetadataKey]: deduplication ? [deduplication] : [''] }
  }

  return enriched
}

const DEFAULT_BATCH_SIZE = 1000

export const DEFAULT_MAX_RECORD_BYTES = 1024 * 1024 // 1 MB default ceiling

export class RecordSizeLimitExceededError extends Error {
  public constructor(
    public readonly limit: number,
    public readonly recordNumber: number,
  ) {
    super(`Record ${recordNumber} exceeded maximum allowed decoded size of ${limit} bytes`)
    this.name = 'RecordSizeLimitExceededError'
  }
}

export interface EventImportStats {
  errors: number
  inserted: number
  processed: number
  skipped: number
}

export interface EventImportLineError {
  lineNumber: number
  reason: string
}

export interface EventImportOptions {
  batchSize?: number
  maxRecordBytes?: number
  onLineError?: (lineError: EventImportLineError) => void
  onProgress?: (stats: EventImportStats) => void
}

type EventImportCandidate = {
  candidate?: unknown
  parseError?: unknown
  recordNumber: number
}

const getErrorMessage = (error: unknown): string => {
  if (error instanceof Error) {
    return error.message
  }

  return String(error)
}

const isDestroyableStream = (
  stream: NodeJS.ReadableStream,
): stream is NodeJS.ReadableStream & { destroy: (error?: Error) => void } => {
  const candidate = stream as { destroy?: unknown }

  return typeof candidate.destroy === 'function'
}

export const createEventBatchPersister =
  (eventRepository: IEventRepository) =>
  async (events: Event[]): Promise<number> => {
    if (!events.length) {
      return 0
    }

    let inserted = 0

    const regularEvents: Event[] = []
    const replaceableEvents: Event[] = []

    for (const event of events) {
      if (isEphemeralEvent(event)) {
        continue
      }

      if (isDeleteEvent(event)) {
        // flush pending batches before applying deletes
        inserted += await eventRepository.createMany(regularEvents.splice(0))
        inserted += await eventRepository.upsertMany(replaceableEvents.splice(0))

        const eventIdsToDelete = event.tags.reduce(
          (ids, tag) =>
            tag.length >= 2 && tag[0] === EventTags.Event && /^[0-9a-f]{64}$/.test(tag[1]) ? [...ids, tag[1]] : ids,
          [] as string[],
        )

        if (eventIdsToDelete.length) {
          await eventRepository.deleteByPubkeyAndIds(event.pubkey, eventIdsToDelete)
        }

        inserted += await eventRepository.create(enrichEventMetadata(event))
        continue
      }

      const enrichedEvent = enrichEventMetadata(event)

      if (isReplaceableEvent(event) || isParameterizedReplaceableEvent(event)) {
        replaceableEvents.push(enrichedEvent)
        continue
      }

      regularEvents.push(enrichedEvent)
    }

    // flush remaining
    inserted += await eventRepository.createMany(regularEvents)
    inserted += await eventRepository.upsertMany(replaceableEvents)

    return inserted
  }

export const createRecordSizeLimiter = (
  maxRecordBytes: number,
  sourceStream?: NodeJS.ReadableStream,
): Transform => {
  let currentRecordBytes = 0
  let currentRecordNumber = 1

  return new Transform({
    transform(chunk: Buffer | string, encoding: BufferEncoding, callback: TransformCallback) {
      const buffer = Buffer.isBuffer(chunk) ? chunk : Buffer.from(chunk, encoding)

      for (let i = 0; i < buffer.length; i++) {
        // 0x0A is newline '\n', 0x0D is carriage return '\r'
        if (buffer[i] === 0x0a) {
          currentRecordBytes = 0
          currentRecordNumber += 1
        } else if (buffer[i] === 0x0d) {
          // Exclude CRLF carriage return from record content count
          continue
        } else {
          currentRecordBytes += 1
          if (currentRecordBytes > maxRecordBytes) {
            const error = new RecordSizeLimitExceededError(maxRecordBytes, currentRecordNumber)
            if (sourceStream && isDestroyableStream(sourceStream)) {
              sourceStream.destroy()
            }
            callback(error)
            return
          }
        }
      }

      callback(null, chunk)
    },
  })
}

export class EventImportService {
  public constructor(
    private readonly persistBatch: (events: Event[]) => Promise<number>,
  ) {}

  public async importFromReadable(
    input: NodeJS.ReadableStream,
    options: EventImportOptions = {},
  ): Promise<EventImportStats> {
    return this.importFromCandidates(this.readJsonlCandidatesFromStream(input, options.maxRecordBytes), options)
  }

  public async importFromJsonl(filePath: string, options: EventImportOptions = {}): Promise<EventImportStats> {
    const stream = fs.createReadStream(filePath, {
      encoding: 'utf-8',
    })

    return this.importFromReadable(stream, options)
  }

  public async importFromJsonArray(filePath: string, options: EventImportOptions = {}): Promise<EventImportStats> {
    return this.importFromCandidates(this.readJsonArrayCandidates(filePath), options)
  }

  private async *readJsonlCandidatesFromStream(
    input: NodeJS.ReadableStream,
    maxRecordBytes: number = DEFAULT_MAX_RECORD_BYTES,
  ): AsyncGenerator<EventImportCandidate> {
    const limiter = createRecordSizeLimiter(maxRecordBytes, input)
    const onSourceError = (err: Error) => {
      limiter.destroy(err)
    }
    input.on('error', onSourceError)
    const guardedStream = input.pipe(limiter)

    const lineReader = readline.createInterface({
      crlfDelay: Infinity,
      input: guardedStream,
    })

    let lineNumber = 0

    try {
      for await (const line of lineReader) {
        lineNumber += 1

        const trimmedLine = line.trim()
        if (!trimmedLine.length) {
          continue
        }

        try {
          yield {
            recordNumber: lineNumber,
            candidate: JSON.parse(trimmedLine),
          }
        } catch (error) {
          yield {
            recordNumber: lineNumber,
            parseError: error,
          }
        }
      }
    } finally {
      input.removeListener('error', onSourceError)
      lineReader.close()
      limiter.destroy()
      if (isDestroyableStream(input)) {
        input.destroy()
      }
    }
  }

  private async *readJsonArrayCandidates(filePath: string): AsyncGenerator<EventImportCandidate> {
    const source = fs.createReadStream(filePath, {
      encoding: 'utf-8',
    })
    const arrayStream = streamArray.withParserAsStream()
    const pipeline = source.pipe(arrayStream)

    try {
      for await (const chunk of pipeline as AsyncIterable<{ key: number; value: unknown }>) {
        yield {
          recordNumber: chunk.key + 1,
          candidate: chunk.value,
        }
      }
    } catch (error) {
      throw new Error(`Invalid JSON array input: ${getErrorMessage(error)}`)
    } finally {
      source.destroy()
    }
  }

  private async importFromCandidates(
    candidates: AsyncIterable<EventImportCandidate>,
    options: EventImportOptions = {},
  ): Promise<EventImportStats> {
    const batchSize =
      typeof options.batchSize === 'number' && Number.isInteger(options.batchSize) && options.batchSize > 0
        ? options.batchSize
        : DEFAULT_BATCH_SIZE

    const onLineError = options.onLineError ?? (() => undefined)
    const onProgress = options.onProgress ?? (() => undefined)

    const validateEventSchema = attemptValidation(eventSchema)

    const batch: Event[] = []
    const stats: EventImportStats = {
      errors: 0,
      inserted: 0,
      processed: 0,
      skipped: 0,
    }

    const flushBatch = async () => {
      if (!batch.length) {
        return
      }

      const currentBatchSize = batch.length
      const inserted = await this.persistBatch(batch)

      if (!Number.isInteger(inserted) || inserted < 0 || inserted > currentBatchSize) {
        throw new Error(`Invalid insert count (${inserted}) for batch size ${currentBatchSize}`)
      }

      stats.inserted += inserted
      stats.skipped += currentBatchSize - inserted
      batch.length = 0

      onProgress({ ...stats })
    }

    for await (const { recordNumber, candidate, parseError } of candidates) {
      if (parseError) {
        stats.processed += 1
        stats.errors += 1
        onLineError({
          lineNumber: recordNumber,
          reason: getErrorMessage(parseError),
        })
        continue
      }

      stats.processed += 1

      let event: Event
      try {
        event = validateEventSchema(candidate) as Event

        if (!(await isEventIdValid(event))) {
          throw new Error('invalid: event id does not match')
        }

        if (!(await isEventSignatureValid(event))) {
          throw new Error('invalid: event signature verification failed')
        }
      } catch (error) {
        stats.errors += 1
        onLineError({
          lineNumber: recordNumber,
          reason: getErrorMessage(error),
        })

        continue
      }

      batch.push(event)

      if (batch.length >= batchSize) {
        await flushBatch()
      }
    }

    await flushBatch()

    return stats
  }
}
