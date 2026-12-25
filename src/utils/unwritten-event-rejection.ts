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

/**
 * The same question for a replaceable event, whose `upsert` also writes nothing when the stored event of its slot
 * is newer, or equally new with a lower id. The submitted id is absent from the table then, so the outcome is read
 * from the slot: a stored event that wins over the submitted one makes it a duplicate, and an empty slot, or one
 * holding an older event, means the insert itself was refused.
 */
export const getUnwrittenReplaceableRejection = async (
  eventRepository: Pick<IEventRepository, 'isEventBanned' | 'findStoredReplaceable'>,
  event: Event,
): Promise<string | undefined> => {
  if (await eventRepository.isEventBanned(event.id)) {
    return 'blocked: this event has been banned by the relay'
  }

  const [stored] = await eventRepository.findStoredReplaceable(event.pubkey, event.kind)
  const keepsTheSlot =
    stored !== undefined &&
    (stored.event_created_at > event.created_at ||
      (stored.event_created_at === event.created_at && stored.event_id.toString('hex') <= event.id))

  return keepsTheSlot ? undefined : 'error: unable to store event'
}
