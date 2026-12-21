import chai from 'chai'
import { connect, createServer, Server, Socket } from 'net'

import { ConnectProxy } from '../../integration/features/support/connect-proxy'

const { expect } = chai

const readAll = (socket: Socket): Promise<string> =>
  new Promise((resolve) => {
    let data = ''
    socket.on('data', (chunk) => {
      data += chunk.toString()
    })
    socket.on('close', () => resolve(data))
    socket.on('error', () => resolve(data))
  })

const openClient = (url: string): Promise<Socket> =>
  new Promise((resolve, reject) => {
    const { port } = new URL(url)
    const socket = connect(Number(port), '127.0.0.1')
    socket.once('connect', () => resolve(socket))
    socket.once('error', reject)
  })

describe('ConnectProxy', () => {
  let proxy: ConnectProxy
  let echo: Server

  const startEcho = async (): Promise<number> => {
    echo = createServer((socket) => socket.on('data', (chunk) => socket.write(chunk)))
    await new Promise<void>((resolve) => echo.listen(0, '127.0.0.1', resolve))
    return (echo.address() as { port: number }).port
  }

  afterEach(async () => {
    await proxy?.stop()
    if (echo?.listening) {
      await new Promise<void>((resolve) => echo.close(() => resolve()))
    }
  })

  it('opens a tunnel to the target and records it', async () => {
    const port = await startEcho()
    proxy = await ConnectProxy.start('accept')

    const client = await openClient(proxy.url)
    const answered = new Promise<string>((resolve) => client.once('data', (chunk) => resolve(chunk.toString())))
    client.write(
      `CONNECT 127.0.0.1:${port} HTTP/1.1\r\nHost: 127.0.0.1:${port}\r\nProxy-Authorization: Basic abc\r\n\r\n`,
    )

    expect(await answered).to.match(/^HTTP\/1\.1 200 /)

    const echoed = new Promise<string>((resolve) => client.once('data', (chunk) => resolve(chunk.toString())))
    client.write('ping')
    expect(await echoed).to.equal('ping')

    expect(proxy.targets).to.deep.equal([`127.0.0.1:${port}`])
    expect(proxy.authorizations).to.deep.equal(['Basic abc'])
    client.destroy()
  })

  it('forwards bytes sent in the same packet as the CONNECT headers', async () => {
    const port = await startEcho()
    proxy = await ConnectProxy.start('accept')

    const client = await openClient(proxy.url)
    let received = ''
    let waiting: { text: string; resolve: () => void } | undefined
    client.on('data', (chunk) => {
      received += chunk.toString()
      if (waiting && received.includes(waiting.text)) {
        waiting.resolve()
      }
    })
    const until = (text: string) =>
      new Promise<void>((resolve) => {
        waiting = { text, resolve }
        if (received.includes(text)) {
          resolve()
        }
      })

    client.write(`CONNECT 127.0.0.1:${port} HTTP/1.1\r\nHost: 127.0.0.1:${port}\r\n\r\nearly`)
    await until('early')

    // The stream is ordered, so a copy of `early` written twice would come back before `late` does.
    client.write('late')
    await until('late')

    // Close our side and wait for the tunnel to end, so bytes that arrive after `late` are counted too.
    const ended = new Promise<void>((resolve) => client.once('end', resolve))
    client.end()
    await ended

    const delimiter = received.indexOf('\r\n\r\n')
    expect(delimiter).to.be.greaterThan(-1)
    expect(received.slice(0, delimiter)).to.match(/^HTTP\/1\.1 200 /)
    expect(received.slice(delimiter + 4)).to.equal('earlylate')
    client.destroy()
  })

  it('answers 403 and opens nothing when it is set to forbid', async () => {
    proxy = await ConnectProxy.start('forbidden')

    const client = await openClient(proxy.url)
    client.write('CONNECT nip05.test:443 HTTP/1.1\r\nHost: nip05.test:443\r\n\r\n')

    expect(await readAll(client)).to.match(/^HTTP\/1\.1 403 /)
    expect(proxy.targets).to.deep.equal(['nip05.test:443'])
    expect(proxy.authorizations).to.deep.equal([undefined])
  })

  it('answers 502 when it is set to fail upstream', async () => {
    proxy = await ConnectProxy.start('bad-gateway')

    const client = await openClient(proxy.url)
    client.write('CONNECT nip05.test:443 HTTP/1.1\r\nHost: nip05.test:443\r\n\r\n')

    expect(await readAll(client)).to.match(/^HTTP\/1\.1 502 /)
  })

  it('closes the connection without an answer when it is set to close', async () => {
    proxy = await ConnectProxy.start('close')

    const client = await openClient(proxy.url)
    client.write('CONNECT nip05.test:443 HTTP/1.1\r\nHost: nip05.test:443\r\n\r\n')

    expect(await readAll(client)).to.equal('')
    expect(proxy.targets).to.deep.equal(['nip05.test:443'])
  })

  it('answers 502 when the target cannot be reached', async () => {
    proxy = await ConnectProxy.start('accept')
    const free = await ConnectProxy.unreachableUrl()
    const closedPort = new URL(free).port

    const client = await openClient(proxy.url)
    client.write(`CONNECT 127.0.0.1:${closedPort} HTTP/1.1\r\nHost: 127.0.0.1:${closedPort}\r\n\r\n`)

    expect(await readAll(client)).to.match(/^HTTP\/1\.1 502 /)
  })

  it('gives each instance its own port', async () => {
    proxy = await ConnectProxy.start()
    const other = await ConnectProxy.start()

    try {
      expect(other.url).to.not.equal(proxy.url)
    } finally {
      await other.stop()
    }
  })

  it('returns a url nothing is listening on for an unreachable proxy', async () => {
    proxy = await ConnectProxy.start()
    const url = await ConnectProxy.unreachableUrl()

    await openClient(url).then(
      (socket) => {
        socket.destroy()
        throw new Error('expected the connection to be refused')
      },
      (error: NodeJS.ErrnoException) => expect(error.code).to.equal('ECONNREFUSED'),
    )
  })
})
