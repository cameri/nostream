import { Event } from '../@types/event'
import { IEventRepository } from '../@types/repositories'

/**
 * Called when a write stored nothing: the event is already there, or the ban trigger refused the insert.
 * The ban may have been lifted since, so the outcome is read from what is stored, not from the ban state alone.
 *
 * Returns the rejection message when the event was refused, and `undefined` when it is stored already,
 * which is the one case that is answered as a duplicate.
 */
export const getUnwrittenEventRejection = async (
  eventRepository: Pick<IEventRepository, 'isEventBanned' | 'isEventStored'>,
  event: Event,
): Promise<string | undefined> => {
  if (await eventRepository.isEventBanned(event.id)) {
    return 'blocked: this event has been banned by the relay'
  }

  if (!(await eventRepository.isEventStored(event.id))) {
    return 'error: unable to store event'
  }

  return undefined
}
