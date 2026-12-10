import { Request, Response } from 'express'

import { IController } from '../../@types/controllers'
import { IEventRepository, INotificationOutboxRepository } from '../../@types/repositories'
import { readAdminModerationLimits, ValidationError } from '../../utils/admin-moderation'
import { readBlockedIps, saveBlockedIpsFromRequest } from '../../utils/admin-ip-block'
import { isSameAddress } from '../../utils/ip-block'
import { recordAdminAuditFromRequest } from '../../utils/record-admin-audit'
import { saveModerationLimitsFromRequest } from '../../utils/admin-moderation-persist'
import { saveRelayInformationFromRequest } from '../../utils/admin-relay-info'
import {
  InvalidParams,
  KIND_CHANGES,
  KIND_LISTS,
  readIp,
  readEventId,
  NIP86_SUPPORTED_METHODS,
  PUBKEY_CHANGES,
  PUBKEY_LISTS,
  readKind,
  readPubkey,
  readRelayInformation,
  RELAY_INFORMATION_FIELDS,
} from '../../utils/nip86-methods'
import { AdminRequest } from '../../handlers/request-handlers/admin-json-body-middleware'

/**
 * NIP-86 relay management over HTTP. The caller is authenticated before it gets here (NIP-98, with the body bound by
 * its payload tag). Only the methods that map onto settings the relay already has are served.
 */
export class PostNip86Controller implements IController {
  public constructor(
    private readonly notificationOutboxRepository: INotificationOutboxRepository,
    private readonly eventRepository: IEventRepository,
  ) {}

  public async handleRequest(request: Request, response: Response): Promise<void> {
    const { method, params } = (request.body ?? {}) as { method?: unknown; params?: unknown }

    if (typeof method !== 'string' || !Array.isArray(params)) {
      this.send(response, 400, { error: 'the body must be {"method": "<method-name>", "params": [...]}' })
      return
    }

    try {
      this.send(response, 200, { result: await this.run(request, method, params) })
    } catch (error) {
      if (error instanceof InvalidParams || error instanceof ValidationError) {
        this.send(response, 200, { error: error.message })
        return
      }

      throw error
    }
  }

  private async run(request: Request, method: string, params: unknown[]): Promise<unknown> {
    if (method === 'supportedmethods') {
      return NIP86_SUPPORTED_METHODS
    }

    if (method === 'listblockedips') {
      return readBlockedIps().map((ip) => ({ ip }))
    }

    if (method === 'blockip' || method === 'unblockip') {
      const ip = readIp(params)
      await saveBlockedIpsFromRequest(
        (current) => {
          const others = current.filter((entry) => !isSameAddress(entry, ip))
          return method === 'blockip' ? [...others, ip] : others
        },
        request,
        this.notificationOutboxRepository,
        { action: method, ip, source: 'nip86', actor: (request as AdminRequest).nip98Pubkey },
      )

      return true
    }

    if (method === 'listbannedevents') {
      return this.eventRepository.findBannedEvents()
    }

    if (method === 'banevent' || method === 'allowevent') {
      const { id, reason } = readEventId(params)
      if (method === 'banevent') {
        await this.eventRepository.banEvent(id, reason)
      } else {
        await this.eventRepository.unbanEvent(id)
      }
      await recordAdminAuditFromRequest('moderation.action', request, {
        action: method,
        eventId: id,
        source: 'nip86',
        actor: (request as AdminRequest).nip98Pubkey,
      })

      return true
    }

    const list = Object.hasOwn(PUBKEY_LISTS, method) ? PUBKEY_LISTS[method] : undefined
    if (list) {
      return readAdminModerationLimits().pubkey[list].map((pubkey) => ({ pubkey }))
    }

    const kindList = Object.hasOwn(KIND_LISTS, method) ? KIND_LISTS[method] : undefined
    if (kindList) {
      // A [min, max] range cannot be written as one kind number, so only the single kinds are returned.
      return readAdminModerationLimits().kind[kindList].filter((entry): entry is number => typeof entry === 'number')
    }

    const kindChange = Object.hasOwn(KIND_CHANGES, method) ? KIND_CHANGES[method] : undefined
    if (kindChange) {
      const kind = readKind(params)
      await saveModerationLimitsFromRequest(
        (current) => ({ ...current, kind: kindChange(current.kind, kind) }),
        request,
        this.notificationOutboxRepository,
        'moderation.action',
        { action: method, kind, source: 'nip86', actor: (request as AdminRequest).nip98Pubkey },
      )

      return true
    }

    const field = Object.hasOwn(RELAY_INFORMATION_FIELDS, method) ? RELAY_INFORMATION_FIELDS[method] : undefined
    if (field) {
      await saveRelayInformationFromRequest(
        field,
        readRelayInformation(field, params),
        request,
        this.notificationOutboxRepository,
        { source: 'nip86', actor: (request as AdminRequest).nip98Pubkey },
      )

      return true
    }

    const change = Object.hasOwn(PUBKEY_CHANGES, method) ? PUBKEY_CHANGES[method] : undefined
    if (!change) {
      throw new InvalidParams(`unsupported method: ${method}`)
    }

    const pubkey = readPubkey(params)
    await saveModerationLimitsFromRequest(
      (current) => ({ ...current, pubkey: change(current.pubkey, pubkey) }),
      request,
      this.notificationOutboxRepository,
      'moderation.action',
      { action: method, pubkey, source: 'nip86', actor: (request as AdminRequest).nip98Pubkey },
    )

    return true
  }

  private send(response: Response, status: number, body: unknown): void {
    response.status(status).setHeader('content-type', 'application/json').send(body)
  }
}
