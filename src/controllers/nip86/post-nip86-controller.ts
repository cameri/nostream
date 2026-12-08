import { Request, Response } from 'express'

import { IController } from '../../@types/controllers'
import { INotificationOutboxRepository } from '../../@types/repositories'
import { AdminModerationLimits, readAdminModerationLimits, ValidationError } from '../../utils/admin-moderation'
import { saveModerationLimitsFromRequest } from '../../utils/admin-moderation-persist'
import { isHexPubkey } from '../../utils/nip43-invites'
import { AdminRequest } from '../../handlers/request-handlers/admin-json-body-middleware'

type PubkeyListChange = (current: AdminModerationLimits['pubkey'], pubkey: string) => AdminModerationLimits['pubkey']

const without = (list: string[], pubkey: string): string[] => list.filter((entry) => entry.toLowerCase() !== pubkey)

const with_ = (list: string[], pubkey: string): string[] => [...without(list, pubkey), pubkey]

// A ban takes the pubkey off the allow list and an allow takes it off the ban list, as NIP-86 asks. Removing a pubkey
// from one list does not put it on the other.
const PUBKEY_CHANGES: Record<string, PubkeyListChange> = {
  banpubkey: (current, pubkey) => ({
    blacklist: with_(current.blacklist, pubkey),
    whitelist: without(current.whitelist, pubkey),
  }),
  unbanpubkey: (current, pubkey) => ({ ...current, blacklist: without(current.blacklist, pubkey) }),
  allowpubkey: (current, pubkey) => ({
    blacklist: without(current.blacklist, pubkey),
    whitelist: with_(current.whitelist, pubkey),
  }),
  unallowpubkey: (current, pubkey) => ({ ...current, whitelist: without(current.whitelist, pubkey) }),
}

const PUBKEY_LISTS: Record<string, keyof AdminModerationLimits['pubkey']> = {
  listbannedpubkeys: 'blacklist',
  listallowedpubkeys: 'whitelist',
}

const NIP86_SUPPORTED_METHODS = ['supportedmethods', ...Object.keys(PUBKEY_CHANGES), ...Object.keys(PUBKEY_LISTS)]

class InvalidParams extends Error {}

const readPubkey = (params: unknown[]): string => {
  const [pubkey, reason] = params

  if (params.length < 1 || params.length > 2 || typeof pubkey !== 'string' || !isHexPubkey(pubkey)) {
    throw new InvalidParams('params must be ["<32-byte-hex-public-key>", "<optional-reason>"]')
  }

  if (reason !== undefined && typeof reason !== 'string') {
    throw new InvalidParams('the reason must be a string')
  }

  return pubkey.toLowerCase()
}

/**
 * NIP-86 relay management over HTTP. The caller is authenticated before it gets here (NIP-98, with the body bound by
 * its payload tag). Only the methods that map onto settings the relay already has are served.
 */
export class PostNip86Controller implements IController {
  public constructor(private readonly notificationOutboxRepository: INotificationOutboxRepository) {}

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

    const list = Object.hasOwn(PUBKEY_LISTS, method) ? PUBKEY_LISTS[method] : undefined
    if (list) {
      return readAdminModerationLimits().pubkey[list].map((pubkey) => ({ pubkey }))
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
