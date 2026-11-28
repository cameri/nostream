import axios from 'axios'
import { createHmac } from 'crypto'

import {
  OperatorNotificationChannelType,
  OperatorNotificationEnvelope,
  OperatorNotificationTarget,
} from '../@types/operator-notifications'

const REQUEST_TIMEOUT_MS = 15_000

// A delivery is a POST whose only interesting part is the status code. Axios would
// otherwise advertise every encoding it can decode, gunzip whatever a receiver sends
// back and buffer the whole result, so a small compressed body that decodes to
// hundreds of megabytes would be charged to this worker's heap for a value nobody
// consumes. The response is therefore taken as a stream and discarded here, and
// `accept-encoding: identity` stops a receiver from compressing it in the first place.
//
// Discarding is bounded rather than deferred: a receiver only owes us a status, and
// making the delivery fail because its body is large would record a notification it
// accepted as failed, which the outbox then retries — a duplicate.
const RESPONSE_DRAIN_LIMIT_BYTES = 8 * 1024

// A streamed response settles at its headers, so axios's own timeout is spent by the
// time the drain starts: a receiver that answers and then stalls would hold this
// promise open forever. The drain gets a deadline of its own.
const RESPONSE_DRAIN_TIMEOUT_MS = 2_000

// The request side is deliberately left unbounded: a `settings.changed` envelope
// carries the changed values, so editing a blacklist alone can produce a body far
// past any small cap, and capping it would drop deliveries that work today.

const deliveryRequestOptions = (headers: Record<string, string> = {}) => ({
  timeout: REQUEST_TIMEOUT_MS,
  headers: { ...headers, 'accept-encoding': 'identity' },
  // Success is the status and only the status. `stream` settles as soon as the
  // headers arrive, so no body is ever buffered or parsed — which also means a
  // receiver answering with HTML, gzip or a large echo cannot fail a delivery it
  // already accepted.
  responseType: 'stream' as const,
  decompress: false,
  validateStatus: (status: number) => status >= 200 && status < 300,
})

const discardResponseBody = async (data: unknown): Promise<void> => {
  const body = data as
    | (NodeJS.ReadableStream & {
        destroy?: () => void
        off?: (event: string, listener: (...args: never[]) => void) => void
      })
    | undefined

  if (!body || typeof body.on !== 'function') {
    return
  }

  await new Promise<void>((resolve) => {
    let drained = 0
    let finished = false
    let deadline: NodeJS.Timeout | undefined

    const onData = (chunk: { length: number }) => {
      drained += chunk.length
      if (drained >= RESPONSE_DRAIN_LIMIT_BYTES) {
        finish()
      }
    }

    // Only this function's listeners are removed: the rest of the stream's
    // bookkeeping belongs to Node and axios.
    const finish = () => {
      if (finished) {
        return
      }
      finished = true
      clearTimeout(deadline)
      body.off?.('data', onData as (...args: never[]) => void)
      body.off?.('end', finish)
      body.off?.('error', finish)
      body.on?.('error', () => {
        // the socket is being dropped on purpose
      })
      body.destroy?.()
      resolve()
    }

    deadline = setTimeout(finish, RESPONSE_DRAIN_TIMEOUT_MS)
    body.on('data', onData)
    body.on('end', finish)
    body.on('error', finish)
  })
}

const postDelivery = async (url: string, body: unknown, headers?: Record<string, string>): Promise<void> => {
  try {
    const response = await axios.post(url, body, deliveryRequestOptions(headers))
    await discardResponseBody(response?.data)
  } catch (error) {
    // A rejected status settles with its body still attached and unread, so without
    // this the socket stays open for every failed attempt — and every retry of it.
    const rejected = (error as { response?: { data?: unknown } } | undefined)?.response
    await discardResponseBody(rejected?.data)
    throw error
  }
}

export const deliverToTarget = async (
  target: OperatorNotificationTarget,
  envelope: OperatorNotificationEnvelope,
): Promise<void> => {
  switch (target.type) {
    case 'http':
      return deliverHttp(target, envelope)
    case 'discord':
      return deliverDiscord(target, envelope)
    case 'slack':
      return deliverSlack(target, envelope)
    case 'telegram':
      return deliverTelegram(target, envelope)
    default:
      throw new Error(`Unsupported notification target type: ${target.type as string}`)
  }
}

const deliverHttp = async (target: OperatorNotificationTarget, envelope: OperatorNotificationEnvelope): Promise<void> => {
  if (!target.url) {
    throw new Error('HTTP notification target requires url')
  }

  const body = JSON.stringify(envelope)
  const headers: Record<string, string> = { 'content-type': 'application/json' }
  if (target.secret) {
    const digest = createHmac('sha256', target.secret).update(body).digest('hex')
    headers['x-nostream-signature'] = `sha256=${digest}`
  }

  await postDelivery(target.url, body, headers)
}

const deliverDiscord = async (
  target: OperatorNotificationTarget,
  envelope: OperatorNotificationEnvelope,
): Promise<void> => {
  if (!target.url) {
    throw new Error('Discord notification target requires webhook url')
  }

  const content = `[${envelope.event}] ${envelope.relay}\n\`\`\`json\n${JSON.stringify(envelope.data, null, 2).slice(0, 1800)}\n\`\`\``

  await postDelivery(target.url, { content })
}

const deliverSlack = async (target: OperatorNotificationTarget, envelope: OperatorNotificationEnvelope): Promise<void> => {
  if (!target.url) {
    throw new Error('Slack notification target requires webhook url')
  }

  await postDelivery(target.url, {
    text: `[${envelope.event}] ${envelope.relay}`,
    blocks: [
      {
        type: 'section',
        text: {
          type: 'mrkdwn',
          text: `*${envelope.event}* on \`${envelope.relay}\`\n\`\`\`${JSON.stringify(envelope.data).slice(0, 2800)}\`\`\``,
        },
      },
    ],
  })
}

const deliverTelegram = async (
  target: OperatorNotificationTarget,
  envelope: OperatorNotificationEnvelope,
): Promise<void> => {
  if (!target.botToken || !target.chatId) {
    throw new Error('Telegram notification target requires botToken and chatId')
  }

  const text = `[${envelope.event}] ${envelope.relay}\n${JSON.stringify(envelope.data).slice(0, 3500)}`
  const url = `https://api.telegram.org/bot${target.botToken}/sendMessage`

  await postDelivery(url, {
    chat_id: target.chatId,
    text,
    disable_web_page_preview: true,
  })
}

export const validateTargetConfig = (target: OperatorNotificationTarget): string | undefined => {
  if (!target.id?.trim()) {
    return 'target id is required'
  }

  if (target.type === 'http' || target.type === 'discord' || target.type === 'slack') {
    if (!target.url?.trim()) {
      return `${target.type} target requires url`
    }
  }

  if (target.type === 'telegram') {
    if (!target.botToken?.trim() || !target.chatId?.trim()) {
      return 'telegram target requires botToken and chatId'
    }
  }

  return undefined
}

export const maskTargetForLog = (target: OperatorNotificationTarget): OperatorNotificationChannelType | string => {
  return `${target.type}:${target.id}`
}
