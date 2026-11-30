import { Agent, AgentOptions } from 'node:https'
import { connect as netConnect, isIP, Socket } from 'node:net'
import { connect as tlsConnect } from 'node:tls'

import { createSafeLookup, isBlockedAddress } from './safe-lookup'

const CONNECT_TIMEOUT_MS = 10_000
const MAX_RESPONSE_HEAD_BYTES = 8 * 1024
const HTTPS_PORT = 443

type Lookup = ReturnType<typeof createSafeLookup>

const hostForAuthority = (address: string): string => (isIP(address) === 6 ? `[${address}]` : address)

/**
 * An https agent that reaches the origin through an HTTP proxy without letting the proxy resolve the name.
 *
 * The host is resolved here, every address is checked, and the proxy is asked for `CONNECT <address>:443` with the
 * address that was checked, so the proxy can only connect to an address this relay validated. TLS then runs through
 * the tunnel with the hostname as `servername`, so the certificate is still checked against the host and not against
 * the pinned address. Every new connection, a redirect target's included, goes through the same steps.
 */
export class PinnedProxyAgent extends Agent {
  private readonly proxy: URL

  private readonly lookup: Lookup

  public constructor(proxyUrl: string, target: string, options: AgentOptions = {}) {
    super(options)
    this.proxy = new URL(proxyUrl)
    if (this.proxy.protocol !== 'http:' && this.proxy.protocol !== 'https:') {
      throw new Error(`unsupported proxy protocol ${this.proxy.protocol} for ${target}`)
    }
    this.lookup = createSafeLookup(target)
  }

  // Node calls this for every new socket and accepts the socket through the callback.
  public createConnection(options: any, callback: (error: Error | null, socket?: Socket) => void): undefined {
    this.tunnel(options).then(
      (socket) => callback(null, socket),
      (error) => callback(error instanceof Error ? error : new Error(String(error))),
    )
    return undefined
  }

  // Every address returned here has been checked; the tunnel is only ever asked for one of them.
  private async resolve(hostname: string): Promise<string[]> {
    if (isIP(hostname)) {
      if (isBlockedAddress(hostname)) {
        throw new Error(`refused target ${hostname} resolving to a private address`)
      }
      return [hostname]
    }

    // Throws when any address of the host is private; nothing has been dialed at that point.
    const [addresses] = await this.lookup(hostname, {})
    return addresses.map((entry) => entry.address)
  }

  private async tunnel(options: { host?: string; hostname?: string; port?: number | string }): Promise<Socket> {
    const hostname = String(options.host ?? options.hostname ?? '')
    const port = Number(options.port) || HTTPS_PORT
    const addresses = await this.resolve(hostname)

    // A host with an address the proxy cannot reach (an AAAA record on an IPv4-only network) is tried on its next
    // checked address, the way a direct connection moves on to the next one.
    let lastError: Error | undefined
    for (const address of addresses) {
      const proxySocket = await this.connectToProxy()

      try {
        await this.requestTunnel(proxySocket, hostname, `${hostForAuthority(address)}:${port}`)
      } catch (error) {
        proxySocket.destroy()
        lastError = error instanceof Error ? error : new Error(String(error))
        continue
      }

      return tlsConnect({ socket: proxySocket, servername: hostname }) as unknown as Socket
    }

    throw lastError ?? new Error(`no address to connect to for ${hostname}`)
  }

  private connectToProxy(): Promise<Socket> {
    const port = Number(this.proxy.port) || (this.proxy.protocol === 'https:' ? 443 : 80)
    const host = this.proxy.hostname.replace(/^\[|\]$/g, '')

    return new Promise((resolve, reject) => {
      const socket: Socket =
        this.proxy.protocol === 'https:'
          ? (tlsConnect({ host, port, servername: host }) as unknown as Socket)
          : netConnect({ host, port })
      const onError = (error: Error) => reject(new Error(`could not reach proxy ${this.proxy.host}: ${error.message}`))
      socket.setTimeout(CONNECT_TIMEOUT_MS, () => {
        socket.destroy()
        reject(new Error(`timed out reaching proxy ${this.proxy.host}`))
      })
      socket.once('error', onError)
      socket.once(this.proxy.protocol === 'https:' ? 'secureConnect' : 'connect', () => {
        socket.off('error', onError)
        socket.setTimeout(0)
        resolve(socket)
      })
    })
  }

  private requestTunnel(socket: Socket, hostname: string, authority: string): Promise<void> {
    const headers = [`CONNECT ${authority} HTTP/1.1`, `Host: ${authority}`]
    if (this.proxy.username) {
      const credentials = `${decodeURIComponent(this.proxy.username)}:${decodeURIComponent(this.proxy.password)}`
      headers.push(`Proxy-Authorization: Basic ${Buffer.from(credentials).toString('base64')}`)
    }

    return new Promise((resolve, reject) => {
      let head = Buffer.alloc(0)
      const fail = (reason: string) => {
        cleanup()
        reject(new Error(`proxy ${this.proxy.host} refused CONNECT to ${hostname}: ${reason}`))
      }
      const onData = (chunk: Buffer) => {
        head = Buffer.concat([head, chunk])
        const end = head.indexOf('\r\n\r\n')
        if (end === -1) {
          if (head.length > MAX_RESPONSE_HEAD_BYTES) {
            fail('response too large')
          }
          return
        }

        const statusLine = head.subarray(0, head.indexOf('\r\n')).toString('latin1')
        const status = /^HTTP\/1\.[01] (\d{3})/.exec(statusLine)?.[1]
        if (!status || status[0] !== '2') {
          fail(statusLine.slice(0, 100) || 'no status line')
          return
        }

        // Bytes after the head would belong to the tunneled TLS stream, which the origin has not started yet.
        cleanup()
        resolve()
      }
      const onClose = () => fail('connection closed')
      const onError = (error: Error) => fail(error.message)
      const timer = setTimeout(() => fail('timed out'), CONNECT_TIMEOUT_MS)
      const cleanup = () => {
        clearTimeout(timer)
        socket.off('data', onData)
        socket.off('close', onClose)
        socket.off('error', onError)
      }

      socket.on('data', onData)
      socket.once('close', onClose)
      socket.once('error', onError)
      socket.write(`${headers.join('\r\n')}\r\n\r\n`)
    })
  }
}
