import { IncomingMessage } from 'http'

import { json, NextFunction, Response } from 'express'

import { AdminRequest } from './admin-json-body-middleware'

export const NIP86_CONTENT_TYPE = 'application/nostr+json+rpc'

const NIP86_JSON_BODY_LIMIT = '64kb'

// Compared by hand: the type-is matcher behind req.is() and the json() `type` option does not match a `+json+rpc` type.
export const isNip86Request = (request: IncomingMessage): boolean =>
  (request.headers['content-type'] ?? '').split(';')[0].trim().toLowerCase() === NIP86_CONTENT_TYPE

// The raw bytes are kept because the NIP-98 payload tag is a hash of them.
const parseNip86JsonBody = json({
  type: isNip86Request,
  limit: NIP86_JSON_BODY_LIMIT,
  verify: (request: AdminRequest, _response, buffer) => {
    request.rawBody = Buffer.from(buffer)
  },
})

export const nip86JsonBodyMiddleware = (request: AdminRequest, response: Response, next: NextFunction) => {
  parseNip86JsonBody(request, response, (error?: unknown) => {
    if (error) {
      const status = (error as { status?: number }).status === 413 ? 413 : 400
      response
        .status(status)
        .setHeader('content-type', 'application/json')
        .send({ error: status === 413 ? 'the request body is too large' : 'the body is not valid JSON' })
      return
    }

    next()
  })
}
