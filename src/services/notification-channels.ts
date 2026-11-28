import axios from 'axios'
import { createHmac } from 'crypto'

import {
  OperatorNotificationChannelType,
  OperatorNotificationEnvelope,
  OperatorNotificationTarget,
} from '../@types/operator-notifications'

const REQUEST_TIMEOUT_MS = 15_000

// A delivery is a POST whose only interesting part is the status code: nothing
// reads the response body. Axios would otherwise advertise every encoding it can
// decode, gunzip whatever a receiver sends back, and buffer the result, so a small
// compressed body that decodes to hundreds of megabytes would be charged to this
// worker's heap for a value nobody consumes. Three settings close that: the adapter
// aborts once the bytes received reach `maxContentLength`, `decompress: false`
// stops a receiver's `content-encoding` from being acted on, and an explicit
// `accept-encoding: identity` stops axios from inviting one in the first place.
export const MAX_RESPONSE_BYTES = 64 * 1024

// Request bodies are built here and bounded at a few kilobytes; this is a guard
// against a future caller passing something larger, not a limit today's payloads
// approach.
export const MAX_REQUEST_BYTES = 64 * 1024

const deliveryRequestOptions = (headers: Record<string, string> = {}) => ({
  timeout: REQUEST_TIMEOUT_MS,
  headers: { ...headers, 'accept-encoding': 'identity' },
  maxContentLength: MAX_RESPONSE_BYTES,
  maxBodyLength: MAX_REQUEST_BYTES,
  decompress: false,
  // `responseType` defaults to json, and axios would parse the body before
  // returning. An explicit empty transform list keeps the bytes raw, so a
  // receiver that answers with HTML or gzip cannot fail a delivery that already
  // succeeded by status.
  transformResponse: [],
  validateStatus: (status: number) => status >= 200 && status < 300,
})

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

  await axios.post(target.url, body, deliveryRequestOptions(headers))
}

const deliverDiscord = async (
  target: OperatorNotificationTarget,
  envelope: OperatorNotificationEnvelope,
): Promise<void> => {
  if (!target.url) {
    throw new Error('Discord notification target requires webhook url')
  }

  const content = `[${envelope.event}] ${envelope.relay}\n\`\`\`json\n${JSON.stringify(envelope.data, null, 2).slice(0, 1800)}\n\`\`\``

  await axios.post(
    target.url,
    { content },
    deliveryRequestOptions(),
  )
}

const deliverSlack = async (target: OperatorNotificationTarget, envelope: OperatorNotificationEnvelope): Promise<void> => {
  if (!target.url) {
    throw new Error('Slack notification target requires webhook url')
  }

  await axios.post(
    target.url,
    {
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
    },
    deliveryRequestOptions(),
  )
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

  await axios.post(
    url,
    {
      chat_id: target.chatId,
      text,
      disable_web_page_preview: true,
    },
    deliveryRequestOptions(),
  )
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
