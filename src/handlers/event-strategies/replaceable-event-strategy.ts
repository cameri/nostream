import { createEventCommandResult } from '../../telemetry/event-metrics'
import { createLogger } from '../../factories/logger-factory'
import { Event } from '../../@types/event'
import { IEventRepository } from '../../@types/repositories'
import { IEventStrategy } from '../../@types/message-handlers'
import { IWebSocketAdapter } from '../../@types/adapters'
import { WebSocketAdapterEvent } from '../../constants/adapter'
import { getUnwrittenReplaceableRejection } from '../../utils/unwritten-event-rejection'

const logger = createLogger('replaceable-event-strategy')

export class ReplaceableEventStrategy implements IEventStrategy<Event, Promise<void>> {
  public constructor(
    private readonly webSocket: IWebSocketAdapter,
    private readonly eventRepository: IEventRepository,
  ) {}

  public async execute(event: Event): Promise<void> {
    logger('received replaceable event: %o', event)
    try {
      const count = await this.eventRepository.upsert(event)
      if (!count) {
        // `upsert` writes nothing for a newer stored event, which is a duplicate, and for a refused insert, which is not.
        const rejection = await getUnwrittenReplaceableRejection(this.eventRepository, event)
        if (rejection) {
          this.webSocket.emit(WebSocketAdapterEvent.Message, createEventCommandResult(event.id, false, rejection))
          return
        }
      }

      this.webSocket.emit(
        WebSocketAdapterEvent.Message,
        createEventCommandResult(event.id, true, count ? '' : 'duplicate:'),
      )
      if (count) {
        this.webSocket.emit(WebSocketAdapterEvent.Broadcast, event)
      }
    } catch (error: unknown) {
      if (error instanceof Error) {
        if (error.message.endsWith('duplicate key value violates unique constraint "events_event_id_unique"')) {
          this.webSocket.emit(
            WebSocketAdapterEvent.Message,
            createEventCommandResult(event.id, false, 'rejected: event already exists'),
          )
          return
        }

        this.webSocket.emit(
          WebSocketAdapterEvent.Message,
          createEventCommandResult(event.id, false, `error: ${error.message}`),
        )
      }
    }
  }
}
