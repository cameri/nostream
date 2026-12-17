import fs from 'fs'
import { StringDecoder } from 'string_decoder'

const streamArrayModule = require('stream-json/streamers/stream-array.js') as {
  default: { withParserAsStream: () => NodeJS.ReadWriteStream }
}
const streamArray = streamArrayModule.default

import { Tag } from '../@types/base'
import { Event } from '../@types/event'
import { IEventRepository, IUserRepository } from '../@types/repositories'

import { EventDeduplicationMetadataKey, EventExpirationTimeMetadataKey, EventKinds, EventTags } from '../constants/base'
import { eventSchema } from '../schemas/event-schema'
import {
  getEventExpiration,
  isDeleteEvent,
  isEphemeralEvent,
  isEventIdValid,
  isEventSignatureValid,
  isParameterizedReplaceableEvent,
  isReplaceableEvent,
  isRequestToVanishEvent,
} from '../utils/event'
import { attemptValidation } from '../utils/validation'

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

// The delete binds these ids plus the author and the excluded kind, and PostgreSQL allows 65,535 bind parameters, so
// no v3 relay can apply a deletion request naming more. The event repository spec pins this count.
export const MAX_IMPORTED_DELETION_TARGETS = 65_533

const isDeletionTargetTag = (tag: Tag): boolean =>
  tag.length >= 2 && tag[0] === EventTags.Event && /^[0-9a-f]{64}$/.test(tag[1])

const getDeletionTargetIds = (event: Event): string[] => {
  const ids = new Set<string>()
  for (const tag of event.tags) {
    if (isDeletionTargetTag(tag)) {
      ids.add(tag[1])
    }
  }

  return [...ids]
}

const namesTooManyDeletionTargets = (event: Event): boolean => {
  const ids = new Set<string>()
  for (const tag of event.tags) {
    if (isDeletionTargetTag(tag)) {
      ids.add(tag[1])
      if (ids.size > MAX_IMPORTED_DELETION_TARGETS) {
        return true
      }
    }
  }

  return false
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

/**
 * The most characters one line of a JSONL file may have. A deletion request naming MAX_IMPORTED_DELETION_TARGETS events
 * is about 4.8 million characters, so this leaves room for it. A line is held whole before it is parsed, and a small
 * compressed file can decode to a single line of any length, so a longer one stops the import instead of being read.
 */
export const MAX_IMPORTED_RECORD_LENGTH = 8_388_608

const LINE_BREAK = /[\r\n]/g

/**
 * Reads the lines of a stream the way `readline` does, a line break being `\n`, `\r\n` or `\r`, but refuses a line longer
 * than `maxLength` before it grows any further: at most `maxLength` characters and one chunk are held at a time. The
 * limit counts the characters of a line without its line break, before the importer trims it. Each chunk is scanned
 * once, however long the line it continues.
 */
async function* readBoundedLines(input: NodeJS.ReadableStream, maxLength: number): AsyncGenerator<string> {
  const decoder = new StringDecoder('utf8')
  // The parts of the line still being read, and their length.
  let parts: string[] = []
  let partsLength = 0
  // A \r ends a line at once, and a \n that follows it, even in the next chunk, belongs to the same line break.
  let skipLineFeed = false
  let lineNumber = 0

  const refuse = (): never => {
    throw new Error(`invalid: line ${lineNumber + 1} is longer than ${maxLength} characters`)
  }

  function* read(text: string): Generator<string> {
    if (text.length === 0) {
      return
    }

    let start = 0
    if (skipLineFeed && text[0] === '\n') {
      start = 1
    }
    skipLineFeed = false

    LINE_BREAK.lastIndex = start
    for (let match = LINE_BREAK.exec(text); match; match = LINE_BREAK.exec(text)) {
      if (partsLength + (match.index - start) > maxLength) {
        refuse()
      }

      const line = parts.length > 0 ? parts.join('') + text.slice(start, match.index) : text.slice(start, match.index)
      parts = []
      partsLength = 0
      lineNumber += 1
      yield line

      start = match.index + 1
      if (text[match.index] === '\r') {
        if (text[start] === '\n') {
          start += 1
        } else if (start === text.length) {
          skipLineFeed = true
        }
      }
      LINE_BREAK.lastIndex = start
    }

    if (start < text.length) {
      partsLength += text.length - start
      if (partsLength > maxLength) {
        refuse()
      }
      parts.push(text.slice(start))
    }
  }

  for await (const chunk of input) {
    yield* read(typeof chunk === 'string' ? chunk : decoder.write(chunk))
  }

  // A character cut off at the end of the input is read as the replacement character, as `readline` reads it.
  yield* read(decoder.end())

  if (partsLength > 0) {
    yield parts.join('')
  }
}

export interface EventImportOptions {
  batchSize?: number
  /** Characters allowed in one line of a JSONL file. Defaults to MAX_IMPORTED_RECORD_LENGTH. */
  maxRecordLength?: number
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

export interface EventBatchPersisterOptions {
  /**
   * When present, events from vanished authors are skipped and a kind-62
   * request applies the same deletion and vanish-state rules as the live
   * event path. Import leaves this out and keeps its historical behavior.
   */
  userRepository?: Pick<IUserRepository, 'isVanished' | 'setVanished'>
  /** This relay's URL, used to honor kind-62 `r` tag targeting. */
  relayUrl?: string
}

export const createEventBatchPersister =
  (eventRepository: IEventRepository, options: EventBatchPersisterOptions = {}) =>
  async (events: Event[]): Promise<number> => {
    if (!events.length) {
      return 0
    }

    let inserted = 0

    const regularEvents: Event[] = []
    const replaceableEvents: Event[] = []
    // A batch often carries many events from the same author. Ask once per
    // author instead of once per event.
    const vanishedByAuthor = new Map<string, Promise<boolean>>()
    const isVanished = (pubkey: string): Promise<boolean> => {
      if (!options.userRepository) {
        return Promise.resolve(false)
      }

      let result = vanishedByAuthor.get(pubkey)
      if (!result) {
        result = options.userRepository.isVanished(pubkey)
        vanishedByAuthor.set(pubkey, result)
      }

      return result
    }

    const flush = async () => {
      inserted += await eventRepository.createMany(regularEvents.splice(0))
      inserted += await eventRepository.upsertMany(replaceableEvents.splice(0))
    }

    for (const event of events) {
      if (options.userRepository && isRequestToVanishEvent(event, options.relayUrl)) {
        // The insert trigger would refuse the banned request itself, but only after it had deleted the author's events.
        // The check is made once, here. A ban of the request that commits after it, while this vanish is being applied,
        // does not undo the vanish: unbanning does not bring the deleted events back either.
        // Pending writes are flushed first, even when the request is skipped: they must not be merged with events
        // that come after it, or two replaceable events of one author would reach a single upsert.
        await flush()

        if (await eventRepository.isEventBanned(event.id)) {
          continue
        }

        // The flag goes first, as in the vanish strategy: the database refuses an insert from a vanished author, so
        // a live publication racing this import cannot land after the deletion.
        await options.userRepository.setVanished(event.pubkey, true)
        await eventRepository.deleteByPubkeyExceptKinds(event.pubkey, [EventKinds.REQUEST_TO_VANISH])
        inserted += await eventRepository.create(enrichEventMetadata(event))
        vanishedByAuthor.set(event.pubkey, Promise.resolve(true))
        continue
      }

      if (await isVanished(event.pubkey)) {
        continue
      }

      if (isEphemeralEvent(event)) {
        continue
      }

      if (isDeleteEvent(event)) {
        // As for a request to vanish: the insert trigger would refuse a banned deletion request, but only after the
        // events it names had been deleted.
        // flush pending batches before applying deletes, and before skipping a banned one
        await flush()

        if (await eventRepository.isEventBanned(event.id)) {
          continue
        }

        const eventIdsToDelete = getDeletionTargetIds(event)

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
    await flush()

    return inserted
  }

export class EventImportService {
  public constructor(private readonly persistBatch: (events: Event[]) => Promise<number>) {}

  public async importFromReadable(
    input: NodeJS.ReadableStream,
    options: EventImportOptions = {},
  ): Promise<EventImportStats> {
    return this.importFromCandidates(
      this.readJsonlCandidatesFromStream(input, options.maxRecordLength ?? MAX_IMPORTED_RECORD_LENGTH),
      options,
    )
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
    maxRecordLength: number,
  ): AsyncGenerator<EventImportCandidate> {
    let lineNumber = 0

    try {
      for await (const line of readBoundedLines(input, maxRecordLength)) {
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

        if (isDeleteEvent(event) && namesTooManyDeletionTargets(event)) {
          throw new Error(`invalid: a deletion request may name at most ${MAX_IMPORTED_DELETION_TARGETS} events`)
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
