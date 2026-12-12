import { createEventCommandResult } from '../../telemetry/event-metrics'
import { createLogger } from '../../factories/logger-factory'
import { Event } from '../../@types/event'
import { IEventRepository } from '../../@types/repositories'
import { IEventStrategy } from '../../@types/message-handlers'
import { IWebSocketAdapter } from '../../@types/adapters'
import { WebSocketAdapterEvent } from '../../constants/adapter'

const logger = createLogger('default-event-strategy')

export class DefaultEventStrategy implements IEventStrategy<Event, Promise<void>> {
  public constructor(
    private readonly webSocket: IWebSocketAdapter,
    private readonly eventRepository: IEventRepository,
  ) {}

  public async execute(event: Event): Promise<void> {
    logger('received event: %o', event)
    const count = await this.eventRepository.create(event)

    // Nothing was written: a duplicate, or a ban that committed after the handler's check made the insert trigger
    // refuse the event. A banned event must not be acknowledged as a duplicate.
    if (!count && (await this.eventRepository.isEventBanned(event.id))) {
      this.webSocket.emit(
        WebSocketAdapterEvent.Message,
        createEventCommandResult(event.id, false, 'blocked: this event has been banned by the relay'),
      )
      return
    }

    this.webSocket.emit(
      WebSocketAdapterEvent.Message,
      createEventCommandResult(event.id, true, count ? '' : 'duplicate:'),
    )

    if (count) {
      this.webSocket.emit(WebSocketAdapterEvent.Broadcast, event)
    }
  }
}
