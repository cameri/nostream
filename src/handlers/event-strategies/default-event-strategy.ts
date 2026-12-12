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

    if (!count) {
      // Nothing was written: a duplicate, or an insert the ban trigger refused. The ban may have been lifted since,
      // so the outcome is read from what is stored, not from the ban state alone.
      if (await this.eventRepository.isEventBanned(event.id)) {
        this.webSocket.emit(
          WebSocketAdapterEvent.Message,
          createEventCommandResult(event.id, false, 'blocked: this event has been banned by the relay'),
        )
        return
      }

      if (!(await this.isStored(event))) {
        this.webSocket.emit(
          WebSocketAdapterEvent.Message,
          createEventCommandResult(event.id, false, 'error: unable to store event'),
        )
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
  }

  private async isStored(event: Event): Promise<boolean> {
    const rows = await this.eventRepository.findByFilters([{ ids: [event.id] }])

    return rows.length > 0
  }
}
