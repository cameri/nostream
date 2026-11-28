import chai from 'chai'
import http from 'http'
import { AddressInfo } from 'net'
import Sinon from 'sinon'
import sinonChai from 'sinon-chai'
import zlib from 'zlib'

// eslint-disable-next-line @typescript-eslint/no-var-requires
const axios = require('axios')
// eslint-disable-next-line @typescript-eslint/no-var-requires
const { OperatorNotificationEventType } = require('../../../src/@types/operator-notifications')
// eslint-disable-next-line @typescript-eslint/no-var-requires
const { MAX_RESPONSE_BYTES, deliverToTarget, validateTargetConfig } = require('../../../src/services/notification-channels')

chai.use(sinonChai)

const { expect } = chai

const envelope = {
  event: OperatorNotificationEventType.ADMISSION_INVOICE_PAID,
  relay: 'wss://relay.example',
  timestamp: new Date().toISOString(),
  data: { invoiceId: 'inv-1' },
}

describe('notification-channels', () => {
  let sandbox: Sinon.SinonSandbox

  beforeEach(() => {
    sandbox = Sinon.createSandbox()
    sandbox.stub(axios, 'post').resolves({ status: 200, data: {} })
  })

  afterEach(() => {
    sandbox.restore()
  })

  it('delivers HTTP webhook payloads', async () => {
    await deliverToTarget(
      { id: 'http-1', type: 'http', enabled: true, url: 'https://example.com/hook' },
      envelope,
    )

    const body = JSON.stringify(envelope)
    expect(axios.post).to.have.been.calledOnceWith(
      'https://example.com/hook',
      body,
      Sinon.match({
        headers: { 'content-type': 'application/json' },
      }),
    )
  })

  it('signs HTTP webhook payloads when a secret is configured', async () => {
    await deliverToTarget(
      {
        id: 'http-1',
        type: 'http',
        enabled: true,
        url: 'https://example.com/hook',
        secret: 'test-secret',
      },
      envelope,
    )

    expect(axios.post).to.have.been.calledOnce
    const [, , config] = axios.post.getCall(0).args
    expect(config.headers['x-nostream-signature']).to.match(/^sha256=[a-f0-9]{64}$/)
  })

  it('delivers Slack webhook payloads', async () => {
    await deliverToTarget(
      { id: 'slack-1', type: 'slack', enabled: true, url: 'https://hooks.slack.com/services/test' },
      envelope,
    )

    expect(axios.post).to.have.been.calledOnce
  })

  it('delivers Telegram bot messages', async () => {
    await deliverToTarget(
      {
        id: 'telegram-1',
        type: 'telegram',
        enabled: true,
        botToken: '123:abc',
        chatId: '-100123',
      },
      envelope,
    )

    expect(axios.post).to.have.been.calledOnceWith(
      'https://api.telegram.org/bot123:abc/sendMessage',
      Sinon.match.object,
      Sinon.match.object,
    )
  })

  it('validates required target fields', () => {
    expect(validateTargetConfig({ id: '', type: 'http', enabled: true, url: 'https://x' })).to.match(/id/)
    expect(validateTargetConfig({ id: 'x', type: 'slack', enabled: true })).to.match(/url/)
    expect(validateTargetConfig({ id: 'x', type: 'telegram', enabled: true, botToken: 't' })).to.match(/chatId/)
  })
})

describe('notification-channels response handling', () => {
  let server: http.Server
  let url: string
  let requests: http.IncomingMessage[]
  let respond: (request: http.IncomingMessage, response: http.ServerResponse) => void

  const target = () => ({ id: 'http-1', type: 'http', enabled: true, url })

  beforeEach(async () => {
    requests = []
    respond = (_request, response) => {
      response.writeHead(200, { 'content-type': 'application/json' })
      response.end('{"ok":true}')
    }

    server = http.createServer((request, response) => {
      requests.push(request)
      response.on('error', () => {
        // the delivery aborts the request when a body runs past the cap
      })
      respond(request, response)
    })
    server.on('clientError', () => {
      // a destroyed socket is the expected ending for the oversized cases
    })

    await new Promise<void>((resolve) => server.listen(0, '127.0.0.1', resolve))
    url = `http://127.0.0.1:${(server.address() as AddressInfo).port}/hook`
  })

  afterEach(async () => {
    server.closeAllConnections()
    await new Promise<void>((resolve) => server.close(() => resolve()))
  })

  it('reports a normal 2xx response as sent and asks the receiver for no compressed response', async () => {
    await deliverToTarget(target() as any, envelope)

    expect(requests).to.have.lengthOf(1)
    expect(requests[0].headers['accept-encoding']).to.equal('identity')
  })

  it('sends a request body larger than the response cap in full', async () => {
    // A settings change carries the changed values, so a blacklist edit alone can
    // produce a body well past 64 KiB. Capping the request would drop those
    // deliveries silently, which is why only the response side is bounded.
    const body = { ...envelope, data: { blacklist: Array.from({ length: 2_000 }, () => 'a'.repeat(64)) } }
    let received = 0
    respond = (request, response) => {
      request.on('data', (chunk: Buffer) => {
        received += chunk.length
      })
      request.on('end', () => {
        response.writeHead(200, { 'content-type': 'application/json' })
        response.end('{"ok":true}')
      })
    }

    await deliverToTarget(target() as any, body)

    expect(JSON.stringify(body).length).to.be.above(MAX_RESPONSE_BYTES)
    expect(received).to.equal(JSON.stringify(body).length)
  })

  it('aborts a response that runs past the cap instead of buffering it', async () => {
    respond = (_request, response) => {
      response.writeHead(200, { 'content-type': 'application/json' })
      const chunk = Buffer.alloc(8 * 1024, 0x61)
      let written = 0
      const write = () => {
        while (written < 4 * MAX_RESPONSE_BYTES) {
          if (!response.write(chunk)) {
            response.once('drain', write)
            return
          }
          written += chunk.length
        }
        response.end()
      }
      write()
    }

    let error: Error | undefined
    try {
      await deliverToTarget(target() as any, envelope)
    } catch (caught) {
      error = caught as Error
    }

    expect(error?.message).to.match(new RegExp(`maxContentLength size of ${MAX_RESPONSE_BYTES} exceeded`))
  })

  it('does not decompress a response, so a small compressed body cannot inflate into the cap', async () => {
    const decoded = Buffer.alloc(4 * MAX_RESPONSE_BYTES, 0x62)
    const encoded = zlib.gzipSync(decoded)
    expect(encoded.length).to.be.below(MAX_RESPONSE_BYTES)

    respond = (_request, response) => {
      response.writeHead(200, { 'content-encoding': 'gzip', 'content-type': 'application/json' })
      response.end(encoded)
    }

    const unzip = Sinon.spy(zlib, 'createUnzip')
    try {
      await deliverToTarget(target() as any, envelope)
    } finally {
      unzip.restore()
    }

    expect(requests).to.have.lengthOf(1)
    expect(unzip).to.not.have.been.called
  })
})
