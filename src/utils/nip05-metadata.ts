import { Event } from '../@types/event'
import { Nip05Verification } from '../@types/nip05'
import { IEventRepository, INip05VerificationRepository } from '../@types/repositories'
import { Settings } from '../@types/settings'
import { EventKinds } from '../constants/base'
import { createLogger } from '../factories/logger-factory'
import {
  extractNip05FromEvent,
  isDomainAllowed,
  Nip05VerificationOutcome,
  parseNip05Identifier,
  verifyNip05Identifier,
} from './nip05'

const logger = createLogger('nip05-metadata')

// A background verification must not restore an identity a newer profile has
// already replaced or removed. Each profile starts a sequence for its author;
// only the newest sequence may write, and the stored profile is checked again
// after the network round-trip. Bookkeeping lives only while a check is pending,
// so a long-running relay does not retain an entry per author.
interface VerificationSequence {
  current: number
  pending: number
}

interface VerificationToken {
  entry: VerificationSequence
  sequence: number
}

const verificationSequences = new Map<string, VerificationSequence>()

const beginVerification = (pubkey: string): VerificationToken => {
  let entry = verificationSequences.get(pubkey)
  if (!entry) {
    entry = { current: 0, pending: 0 }
    verificationSequences.set(pubkey, entry)
  }

  entry.current += 1
  entry.pending += 1

  return { entry, sequence: entry.current }
}

const isCurrentVerification = (pubkey: string, token: VerificationToken): boolean => {
  const entry = verificationSequences.get(pubkey)

  return entry === token.entry && token.entry.current === token.sequence
}

/** Drop the bookkeeping once no check for this author is pending. */
const finishVerification = (pubkey: string, token: VerificationToken): void => {
  const entry = verificationSequences.get(pubkey)
  if (entry !== token.entry) {
    return
  }

  entry.pending -= 1
  if (entry.pending <= 0) {
    verificationSequences.delete(pubkey)
  }
}

export interface Nip05MetadataContext {
  settings: () => Settings
  eventRepository?: Pick<IEventRepository, 'findStoredReplaceable'>
  nip05VerificationRepository?: Pick<
    INip05VerificationRepository,
    'findByPubkey' | 'upsert' | 'upsertIfCurrentProfile' | 'deleteByPubkey'
  >
}

/**
 * Mirrors which of two kind-0 events the replaceable upsert keeps: the later
 * created_at, and for equal created_at the lower id. The stored profile is read
 * the way the upsert sees it, so a profile that subscriptions hide (a NIP-56
 * report, a soft delete) still holds the slot. A stored profile that is not
 * newer does not count as superseding.
 */
export const isSupersededProfile = async (
  event: Event,
  eventRepository: Pick<IEventRepository, 'findStoredReplaceable'>,
): Promise<boolean> => {
  const [stored] = await eventRepository.findStoredReplaceable(event.pubkey, EventKinds.SET_METADATA)
  if (!stored) {
    return false
  }

  const storedId = stored.event_id.toString('hex')
  return (
    stored.event_created_at > event.created_at ||
    (stored.event_created_at === event.created_at && storedId < event.id)
  )
}

/**
 * A kind-0 profile the relay already replaced with a newer one is still
 * accepted by the replaceable-event strategy (the write is a no-op and the
 * client gets `duplicate:`), but it must not change the author's NIP-05 state:
 * replaying someone's older signed profile would otherwise delete or swap the
 * verification that belongs to their current profile. Only a profile that is
 * the author's current one is processed.
 */
export const processNip05MetadataIfCurrent = async (
  event: Event,
  context: Nip05MetadataContext,
): Promise<void> => {
  const nip05Settings = context.settings().nip05
  if (event.kind === EventKinds.SET_METADATA && nip05Settings && nip05Settings.mode !== 'disabled') {
    if (context.eventRepository) {
      try {
        if (await isSupersededProfile(event, context.eventRepository)) {
          logger('kind-0 %s from %s was replaced by a newer profile, NIP-05 left as is', event.id, event.pubkey)
          return
        }
      } catch (error) {
        // Not being able to tell is not a reason to skip a genuine profile update.
        logger('unable to check whether kind-0 %s is the current profile: %o', event.id, error)
      }
    }
  }

  processNip05Metadata(event, context)
}

/** Verify a kind-0 profile's NIP-05 identifier in the background and upsert the result. */
export const processNip05Metadata = (event: Event, context: Nip05MetadataContext): void => {
  const nip05Settings = context.settings().nip05
  if (!nip05Settings || nip05Settings.mode === 'disabled') {
    return
  }

  if (event.kind !== EventKinds.SET_METADATA) {
    return
  }

  const repo = context.nip05VerificationRepository
  if (!repo) {
    return
  }

  const token = beginVerification(event.pubkey)
  const finish = () => finishVerification(event.pubkey, token)

  const nip05Identifier = extractNip05FromEvent(event)
  if (!nip05Identifier) {
    repo.deleteByPubkey(event.pubkey).catch((error) => {
      logger('failed to remove NIP-05 verification for %s: %o', event.pubkey, error)
    })
    finish()
    return
  }

  const parsed = parseNip05Identifier(nip05Identifier)
  if (!parsed) {
    finish()
    return
  }

  if (!isDomainAllowed(parsed.domain, nip05Settings.domainWhitelist, nip05Settings.domainBlacklist)) {
    logger('NIP-05 domain %s not allowed for %s', parsed.domain, event.pubkey)
    finish()
    return
  }

  Promise.all([repo.findByPubkey(event.pubkey), verifyNip05Identifier(nip05Identifier, event.pubkey)])
    .then(async ([existing, outcome]) => {
      if (!isCurrentVerification(event.pubkey, token)) {
        logger('kind-0 %s from %s was superseded while verifying, NIP-05 left as is', event.id, event.pubkey)
        return 0
      }

      if (context.eventRepository) {
        try {
          if (await isSupersededProfile(event, context.eventRepository)) {
            logger('kind-0 %s from %s was replaced by a newer profile, NIP-05 left as is', event.id, event.pubkey)
            return 0
          }
        } catch (error) {
          // The sequence guard still prevents an older in-process check from winning.
          logger('unable to re-check whether kind-0 %s is current: %o', event.id, error)
        }
      }

      const verification = buildMetadataVerification(event.pubkey, nip05Identifier, parsed.domain, existing, outcome)
      if (repo.upsertIfCurrentProfile) {
        return repo.upsertIfCurrentProfile(verification, event.id)
      }

      return repo.upsert(verification)
    })
    .catch((error) => {
      logger('NIP-05 verification failed for %s: %o', event.pubkey, error)
    })
    .finally(finish)
}

/**
 * Build the row to upsert after a kind-0 verification attempt.
 *
 * - `verified` resets failureCount and refreshes lastVerifiedAt.
 * - `mismatch` / `invalid` are definitive: flip to unverified, null out
 *   lastVerifiedAt (the author is no longer the domain's owner), and bump
 *   failureCount relative to any prior row.
 * - `error` is transient: keep the prior isVerified/lastVerifiedAt so
 *   previously-verified authors aren't blocked by a single network hiccup, but
 *   only when the identifier is the one that was verified. A changed identifier
 *   (or domain) has not been proven yet, so it starts unverified instead of
 *   inheriting the earlier identity's verification. failureCount and
 *   lastCheckedAt are bumped either way so the re-verification backoff can
 *   take effect.
 */
export const buildMetadataVerification = (
  pubkey: string,
  nip05: string,
  domain: string,
  existing: Nip05Verification | undefined,
  outcome: Nip05VerificationOutcome,
): Nip05Verification => {
  const now = new Date()
  const priorFailureCount = existing?.failureCount ?? 0
  const createdAt = existing?.createdAt ?? now

  switch (outcome.status) {
    case 'verified':
      return {
        pubkey,
        nip05,
        domain,
        isVerified: true,
        lastVerifiedAt: now,
        lastCheckedAt: now,
        failureCount: 0,
        createdAt,
        updatedAt: now,
      }
    case 'mismatch':
    case 'invalid':
      return {
        pubkey,
        nip05,
        domain,
        isVerified: false,
        lastVerifiedAt: null,
        lastCheckedAt: now,
        failureCount: priorFailureCount + 1,
        createdAt,
        updatedAt: now,
      }
    case 'error':
    default: {
      const sameIdentity =
        existing !== undefined &&
        existing.nip05.toLowerCase() === nip05.toLowerCase() &&
        existing.domain.toLowerCase() === domain.toLowerCase()

      return {
        pubkey,
        nip05,
        domain,
        isVerified: sameIdentity ? existing.isVerified : false,
        lastVerifiedAt: sameIdentity ? existing.lastVerifiedAt : null,
        lastCheckedAt: now,
        failureCount: priorFailureCount + 1,
        createdAt,
        updatedAt: now,
      }
    }
  }
}
