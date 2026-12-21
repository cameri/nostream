import { createServer, IncomingMessage, Server } from 'http'
import { AddressInfo, connect } from 'net'
import { Duplex } from 'stream'

// What the proxy does with a CONNECT request. `accept` opens the tunnel, the others stand in for a proxy that
// refuses, fails upstream, or drops the connection without answering.
export type ConnectProxyBehaviour = 'accept' | 'forbidden' | 'bad-gateway' | 'close'

const STATUS_LINES: Record<'forbidden' | 'bad-gateway', string> = {
  forbidden: 'HTTP/1.1 403 Forbidden',
  'bad-gateway': 'HTTP/1.1 502 Bad Gateway',
}

// A small HTTP CONNECT proxy for the integration scenarios. It records the target of every CONNECT (`host:port`, as the
// client wrote it) and the `Proxy-Authorization` header, so a step can assert on what the relay sent without reading a
// container log. Each instance listens on its own loopback port, because `src/utils/nip05.ts` keeps one agent per proxy
// URL and a shared port would carry a tunnel from one scenario into the next.
export class ConnectProxy {
  public readonly targets: string[] = []
  public readonly authorizations: (string | undefined)[] = []

  private readonly sockets = new Set<Duplex>()

  private constructor(
    private readonly server: Server,
    private readonly behaviour: ConnectProxyBehaviour,
  ) {}

  public static async start(behaviour: ConnectProxyBehaviour = 'accept'): Promise<ConnectProxy> {
    const server = createServer()
    const proxy = new ConnectProxy(server, behaviour)

    server.on('connect', (request, socket, head) => proxy.handle(request, socket, head))
    await new Promise<void>((resolve) => server.listen(0, '127.0.0.1', resolve))

    return proxy
  }

  // A proxy URL nothing was listening on when it was made: the port is taken from a server that is closed again. It is
  // not reserved, so start any other listener before calling this to keep it from being handed the same port.
  public static async unreachableUrl(): Promise<string> {
    const server = createServer()
    await new Promise<void>((resolve) => server.listen(0, '127.0.0.1', resolve))
    const { port } = server.address() as AddressInfo
    await new Promise<void>((resolve) => server.close(() => resolve()))

    return `http://127.0.0.1:${port}`
  }

  public get url(): string {
    return `http://127.0.0.1:${(this.server.address() as AddressInfo).port}`
  }

  public async stop(): Promise<void> {
    for (const socket of this.sockets) {
      socket.destroy()
    }
    await new Promise<void>((resolve) => this.server.close(() => resolve()))
  }

  private handle(request: IncomingMessage, client: Duplex, head: Buffer): void {
    this.sockets.add(client)
    client.on('close', () => this.sockets.delete(client))
    client.on('error', () => client.destroy())

    this.targets.push(request.url ?? '')
    this.authorizations.push(request.headers['proxy-authorization'])

    if (this.behaviour === 'close') {
      client.destroy()
      return
    }

    if (this.behaviour !== 'accept') {
      client.end(`${STATUS_LINES[this.behaviour]}\r\nConnection: close\r\n\r\n`)
      return
    }

    const separator = (request.url ?? '').lastIndexOf(':')
    const host = (request.url ?? '').slice(0, separator).replace(/^\[|\]$/g, '')
    const port = Number((request.url ?? '').slice(separator + 1))

    const upstream = connect(port, host)
    this.sockets.add(upstream)
    upstream.on('close', () => this.sockets.delete(upstream))
    let tunnelled = false
    upstream.on('error', () => {
      // Before the tunnel is open the client is owed an answer; after it, a reset is all there is to give.
      if (tunnelled) {
        client.destroy()
      } else {
        client.end('HTTP/1.1 502 Bad Gateway\r\nConnection: close\r\n\r\n')
      }
    })
    upstream.on('connect', () => {
      tunnelled = true
      client.write('HTTP/1.1 200 Connection Established\r\n\r\n')
      // Bytes the client sent in the same packet as the CONNECT headers belong to the tunnel.
      if (head.length > 0) {
        upstream.write(head)
      }
      upstream.pipe(client)
      client.pipe(upstream)
    })
  }
}
