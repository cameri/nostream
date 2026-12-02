import { execFileSync } from 'node:child_process'
import dns from 'node:dns'
import fs from 'node:fs'
import { AddressInfo, connect as netConnect, createServer, Server, Socket } from 'node:net'
import os from 'node:os'
import path from 'node:path'
import tls from 'node:tls'
import chai from 'chai'
import chaiAsPromised from 'chai-as-promised'
import Sinon from 'sinon'
import sinonChai from 'sinon-chai'

chai.use(chaiAsPromised)
chai.use(sinonChai)

import { PinnedProxyAgent } from '../../../src/utils/pinned-proxy-agent'

const { expect } = chai

describe('PinnedProxyAgent', () => {
  const sandbox = Sinon.createSandbox()
  const servers: Server[] = []
  let dnsLookup: Sinon.SinonStub
  let tlsConnect: Sinon.SinonStub

  // A proxy on 127.0.0.1 that records what it is asked. It answers the CONNECTs in turn with `replies`, the last one
  // for every later request.
  const startProxy = async (...replies: string[]) => {
    const proxy = { connections: 0, requests: [] as string[], url: '' }
    const server = createServer((socket) => {
      proxy.connections += 1
      let received = ''
      socket.on('data', (chunk) => {
        received += chunk.toString('latin1')
        if (received.includes('\r\n\r\n')) {
          proxy.requests.push(received)
          socket.write(replies[Math.min(proxy.requests.length, replies.length) - 1])
        }
      })
      socket.on('error', () => undefined)
    })
    servers.push(server)
    await new Promise<void>((resolve) => server.listen(0, '127.0.0.1', resolve))
    proxy.url = `http://127.0.0.1:${(server.address() as AddressInfo).port}`
    return proxy
  }

  const connect = (agent: PinnedProxyAgent, host: string) =>
    new Promise<Socket>((resolve, reject) => {
      agent.createConnection({ host, port: 443 }, (error, socket) =>
        error ? reject(error) : resolve(socket as Socket),
      )
    })

  beforeEach(() => {
    dnsLookup = sandbox.stub(dns.promises, 'lookup')
    // The tunnel is answered by a plain TCP server, so there is no TLS server to handshake with.
    tlsConnect = sandbox.stub(tls, 'connect').callsFake((options: any) => options.socket)
  })

  afterEach(async () => {
    sandbox.restore()
    await Promise.all(servers.splice(0).map((server) => new Promise((resolve) => server.close(resolve))))
  })

  it('asks the proxy for the address it resolved, not for the host name', async () => {
    const proxy = await startProxy('HTTP/1.1 200 Connection established\r\n\r\n')
    dnsLookup.resolves([{ address: '93.184.216.34', family: 4 }])

    const socket = await connect(new PinnedProxyAgent(proxy.url, 'NIP-05'), 'example.com')
    socket.destroy()

    expect(proxy.requests).to.have.length(1)
    expect(proxy.requests[0]).to.match(/^CONNECT 93\.184\.216\.34:443 HTTP\/1\.1\r\n/)
    expect(proxy.requests[0]).to.include('Host: 93.184.216.34:443')
    expect(proxy.requests[0]).not.to.include('example.com')
  })

  it('runs TLS through the tunnel with the host name as servername', async () => {
    const proxy = await startProxy('HTTP/1.1 200 OK\r\n\r\n')
    dnsLookup.resolves([{ address: '93.184.216.34', family: 4 }])

    const socket = await connect(new PinnedProxyAgent(proxy.url, 'NIP-05'), 'example.com')
    socket.destroy()

    expect(tlsConnect).to.have.been.calledOnce
    expect(tlsConnect.firstCall.args[0].servername).to.equal('example.com')
  })

  it('sends proxy credentials from the proxy URL', async () => {
    const proxy = await startProxy('HTTP/1.1 200 OK\r\n\r\n')
    dnsLookup.resolves([{ address: '93.184.216.34', family: 4 }])
    const url = proxy.url.replace('http://', 'http://relay:p%40ss@')

    const socket = await connect(new PinnedProxyAgent(url, 'NIP-05'), 'example.com')
    socket.destroy()

    expect(proxy.requests[0]).to.include(`Proxy-Authorization: Basic ${Buffer.from('relay:p@ss').toString('base64')}`)
  })

  it('writes an IPv6 address in brackets', async () => {
    const proxy = await startProxy('HTTP/1.1 200 OK\r\n\r\n')
    dnsLookup.resolves([{ address: '2606:4700::1', family: 6 }])

    const socket = await connect(new PinnedProxyAgent(proxy.url, 'NIP-05'), 'example.com')
    socket.destroy()

    expect(proxy.requests[0]).to.match(/^CONNECT \[2606:4700::1\]:443 HTTP\/1\.1\r\n/)
  })

  it('does not contact the proxy for a host that resolves to a private address', async () => {
    const proxy = await startProxy('HTTP/1.1 200 OK\r\n\r\n')
    const agent = new PinnedProxyAgent(proxy.url, 'NIP-05')

    for (const address of ['127.0.0.1', '10.0.0.5', '192.168.1.1', '169.254.169.254', '::1']) {
      dnsLookup.resolves([{ address, family: address.includes(':') ? 6 : 4 }])
      await expect(connect(agent, 'internal.example')).to.be.rejectedWith(
        'refused NIP-05 target internal.example resolving to a private address',
      )
    }

    expect(proxy.connections).to.equal(0)
    expect(tlsConnect).not.to.have.been.called
  })

  it('refuses a host when any one of its addresses is private', async () => {
    const proxy = await startProxy('HTTP/1.1 200 OK\r\n\r\n')
    dnsLookup.resolves([
      { address: '93.184.216.34', family: 4 },
      { address: '127.0.0.1', family: 4 },
    ])

    await expect(connect(new PinnedProxyAgent(proxy.url, 'NIP-05'), 'rebind.example')).to.be.rejectedWith(
      'resolving to a private address',
    )
    expect(proxy.connections).to.equal(0)
  })

  it('resolves and checks every new connection, as a redirect target needs', async () => {
    const proxy = await startProxy('HTTP/1.1 200 OK\r\n\r\n')
    const agent = new PinnedProxyAgent(proxy.url, 'NIP-05')
    dnsLookup.withArgs('first.example').resolves([{ address: '93.184.216.34', family: 4 }])
    dnsLookup.withArgs('second.example').resolves([{ address: '100.100.100.200', family: 4 }])

    const socket = await connect(agent, 'first.example')
    socket.destroy()
    await expect(connect(agent, 'second.example')).to.be.rejectedWith('resolving to a private address')

    expect(proxy.requests).to.have.length(1)
    expect(proxy.requests[0]).to.include('CONNECT 93.184.216.34:443')
  })

  it('moves on to the next checked address when the proxy cannot reach one', async () => {
    const proxy = await startProxy('HTTP/1.1 502 Bad Gateway\r\n\r\n', 'HTTP/1.1 200 OK\r\n\r\n')
    dnsLookup.resolves([
      { address: '2606:4700::1', family: 6 },
      { address: '93.184.216.34', family: 4 },
    ])

    const socket = await connect(new PinnedProxyAgent(proxy.url, 'NIP-05'), 'example.com')
    socket.destroy()

    expect(proxy.requests.map((request) => request.split(' ')[1])).to.deep.equal([
      '[2606:4700::1]:443',
      '93.184.216.34:443',
    ])
  })

  it('names the proxy and the host when the proxy refuses the CONNECT', async () => {
    const proxy = await startProxy('HTTP/1.1 403 Forbidden\r\n\r\n')
    dnsLookup.resolves([{ address: '93.184.216.34', family: 4 }])
    const host = new URL(proxy.url).host

    await expect(connect(new PinnedProxyAgent(proxy.url, 'NIP-05'), 'example.com')).to.be.rejectedWith(
      `proxy ${host} refused CONNECT to example.com: HTTP/1.1 403 Forbidden`,
    )
    expect(tlsConnect).not.to.have.been.called
  })

  it('names the proxy when it cannot be reached', async () => {
    dnsLookup.resolves([{ address: '93.184.216.34', family: 4 }])
    const server = createServer()
    await new Promise<void>((resolve) => server.listen(0, '127.0.0.1', resolve))
    const url = `http://127.0.0.1:${(server.address() as AddressInfo).port}`
    await new Promise((resolve) => server.close(resolve)) // nothing listens on it any more

    await expect(connect(new PinnedProxyAgent(url, 'NIP-05'), 'example.com')).to.be.rejectedWith(
      `could not reach proxy ${new URL(url).host} for example.com`,
    )
  })

  it('refuses a reply whose head is over the limit, however it is split into chunks', async () => {
    const oversized = `HTTP/1.1 200 OK\r\nX-Padding: ${'a'.repeat(9 * 1024)}\r\n\r\n`
    const proxy = await startProxy(oversized)
    dnsLookup.resolves([{ address: '93.184.216.34', family: 4 }])

    await expect(connect(new PinnedProxyAgent(proxy.url, 'NIP-05'), 'example.com')).to.be.rejectedWith(
      'refused CONNECT to example.com: response too large',
    )
    expect(tlsConnect).not.to.have.been.called
  })

  describe('the size limit of the proxy reply head', () => {
    const limit = 8 * 1024
    const terminator = '\r\n\r\n'
    // A reply whose head is `size` bytes long, without the terminator.
    const replyOfHeadSize = (size: number) => {
      const start = 'HTTP/1.1 200 OK\r\nX-Padding: '
      return `${start}${'a'.repeat(size - start.length)}${terminator}`
    }

    // A proxy that sends its reply in two writes, split `at` bytes in.
    const startSplittingProxy = async (reply: string, at: number) => {
      const server = createServer((socket) => {
        socket.on('error', () => undefined)
        socket.once('data', () => {
          socket.write(reply.slice(0, at))
          setTimeout(() => socket.write(reply.slice(at)), 20)
        })
      })
      servers.push(server)
      await new Promise<void>((resolve) => server.listen(0, '127.0.0.1', resolve))
      return `http://127.0.0.1:${(server.address() as AddressInfo).port}`
    }

    const attempt = async (size: number, at: number) => {
      dnsLookup.resolves([{ address: '93.184.216.34', family: 4 }])
      const url = await startSplittingProxy(replyOfHeadSize(size), at)
      return connect(new PinnedProxyAgent(url, 'NIP-05'), 'example.com')
    }

    for (const offset of [0, 1, 2, 3, 4]) {
      it(`accepts a head at the limit when the chunk ends ${offset} byte(s) into the terminator`, async () => {
        const socket = await attempt(limit, limit + offset)
        socket.destroy()
      })

      it(`refuses a head over the limit when the chunk ends ${offset} byte(s) into the terminator`, async () => {
        await expect(attempt(limit + 1, limit + 1 + offset)).to.be.rejectedWith('response too large')
      })
    }
  })

  it('gives up when resolving the host takes longer than the setup time, without contacting the proxy', async () => {
    const proxy = await startProxy('HTTP/1.1 200 OK\r\n\r\n')
    dnsLookup.returns(new Promise(() => undefined)) // never answers

    await expect(
      connect(new PinnedProxyAgent(proxy.url, 'NIP-05', { setupTimeoutMs: 50 }), 'example.com'),
    ).to.be.rejectedWith(`timed out setting up a tunnel to example.com through proxy ${new URL(proxy.url).host}`)
    expect(proxy.connections).to.equal(0)
  })

  it('gives up and closes the proxy connection when the proxy never answers the CONNECT', async () => {
    let closed = false
    const server = createServer((socket) => {
      socket.on('close', () => {
        closed = true
      })
      socket.on('error', () => undefined)
      socket.resume() // read, so the close of the other end is seen
    })
    servers.push(server)
    await new Promise<void>((resolve) => server.listen(0, '127.0.0.1', resolve))
    const url = `http://127.0.0.1:${(server.address() as AddressInfo).port}`
    dnsLookup.resolves([{ address: '93.184.216.34', family: 4 }])

    await expect(
      connect(new PinnedProxyAgent(url, 'NIP-05', { setupTimeoutMs: 100 }), 'example.com'),
    ).to.be.rejectedWith('timed out setting up a tunnel to example.com')
    await new Promise((resolve) => setTimeout(resolve, 50))

    expect(closed).to.equal(true)
  })

  it('rejects a proxy URL that is not http or https', () => {
    expect(() => new PinnedProxyAgent('socks5://127.0.0.1:1080', 'NIP-05')).to.throw('unsupported proxy protocol')
  })
})

describe('PinnedProxyAgent over real TLS', () => {
  const sandbox = Sinon.createSandbox()
  const servers: Server[] = []
  let dir: string
  let originCert: string
  let originKey: string
  let proxyCert: string
  let proxyKey: string
  let dnsLookup: Sinon.SinonStub

  const makeCertificate = (name: string, altName: string) => {
    const key = path.join(dir, `${name}.key`)
    const cert = path.join(dir, `${name}.pem`)
    execFileSync(
      'openssl',
      ['req', '-x509', '-newkey', 'rsa:2048', '-nodes', '-keyout', key, '-out', cert, '-days', '2'].concat([
        '-subj',
        `/CN=${name}`,
        '-addext',
        `subjectAltName=${altName}`,
      ]),
      { stdio: 'ignore' },
    )
    return { key: fs.readFileSync(key, 'utf8'), cert: fs.readFileSync(cert, 'utf8') }
  }

  const listen = async (server: Server) => {
    servers.push(server)
    await new Promise<void>((resolve) => server.listen(0, '127.0.0.1', resolve))
    return (server.address() as AddressInfo).port
  }

  // The origin is a TLS server whose certificate is for good.example.
  const startOrigin = () =>
    listen(
      tls.createServer({ key: originKey, cert: originCert }, (socket) => {
        socket.on('error', () => undefined)
        socket.end('hello')
      }),
    )

  // A tunnel that answers any CONNECT and then relays to the origin, whatever address was asked for.
  const relay = (socket: Socket, originPort: number, authorities: string[]) => {
    socket.on('error', () => undefined)
    socket.once('data', (data) => {
      authorities.push(/^CONNECT (\S+) /.exec(data.toString())?.[1] ?? '')
      const upstream = netConnect({ host: '127.0.0.1', port: originPort }, () => {
        socket.write('HTTP/1.1 200 Connection established\r\n\r\n')
        socket.pipe(upstream)
        upstream.pipe(socket)
      })
      upstream.on('error', () => socket.destroy())
    })
  }

  const handshake = (socket: Socket) =>
    new Promise<tls.TLSSocket>((resolve, reject) => {
      const secure = socket as tls.TLSSocket
      secure.once('secureConnect', () => resolve(secure))
      secure.once('error', reject)
    })

  const open = (agent: PinnedProxyAgent, host: string) =>
    new Promise<Socket>((resolve, reject) => {
      agent.createConnection({ host, port: 443 }, (error, socket) =>
        error ? reject(error) : resolve(socket as Socket),
      )
    })

  before(function () {
    try {
      execFileSync('openssl', ['version'], { stdio: 'ignore' })
    } catch {
      this.skip() // needs the openssl binary to make test certificates
    }
    dir = fs.mkdtempSync(path.join(os.tmpdir(), 'nostream-pinned-proxy-'))
    const origin = makeCertificate('good.example', 'DNS:good.example')
    const proxy = makeCertificate('proxy', 'IP:127.0.0.1')
    originCert = origin.cert
    originKey = origin.key
    proxyCert = proxy.cert
    proxyKey = proxy.key
  })

  after(() => {
    if (dir) {
      fs.rmSync(dir, { recursive: true, force: true })
    }
  })

  beforeEach(() => {
    dnsLookup = sandbox.stub(dns.promises, 'lookup').resolves([{ address: '93.184.216.34', family: 4 }] as any)
  })

  afterEach(async () => {
    sandbox.restore()
    await Promise.all(servers.splice(0).map((server) => new Promise((resolve) => server.close(resolve))))
  })

  it('accepts the certificate of the host, through a tunnel to a pinned address', async () => {
    const originPort = await startOrigin()
    const authorities: string[] = []
    const proxyPort = await listen(createServer((socket) => relay(socket, originPort, authorities)))
    const agent = new PinnedProxyAgent(`http://127.0.0.1:${proxyPort}`, 'NIP-05', { ca: originCert })

    const socket = await handshake(await open(agent, 'good.example'))

    expect(socket.authorized).to.equal(true)
    expect(authorities).to.deep.equal(['93.184.216.34:443'])
    socket.destroy()
  })

  it('rejects a certificate that is not for the host, so servername is the host and not the pinned address', async () => {
    const originPort = await startOrigin()
    const proxyPort = await listen(createServer((socket) => relay(socket, originPort, [])))
    const agent = new PinnedProxyAgent(`http://127.0.0.1:${proxyPort}`, 'NIP-05', { ca: originCert })

    await expect(handshake(await open(agent, 'other.example'))).to.be.rejectedWith(/altnames|not in the cert/i)
  })

  it('rejects a certificate the agent does not trust', async () => {
    const originPort = await startOrigin()
    const proxyPort = await listen(createServer((socket) => relay(socket, originPort, [])))
    const agent = new PinnedProxyAgent(`http://127.0.0.1:${proxyPort}`, 'NIP-05')

    await expect(handshake(await open(agent, 'good.example'))).to.be.rejectedWith(/self.signed|unable to verify/i)
  })

  it('reaches the proxy over TLS when the proxy URL is https', async () => {
    const originPort = await startOrigin()
    const authorities: string[] = []
    const proxyPort = await listen(
      tls.createServer({ key: proxyKey, cert: proxyCert }, (socket) =>
        relay(socket as Socket, originPort, authorities),
      ),
    )
    const agent = new PinnedProxyAgent(`https://127.0.0.1:${proxyPort}`, 'NIP-05', { ca: [originCert, proxyCert] })

    const socket = await handshake(await open(agent, 'good.example'))

    expect(socket.authorized).to.equal(true)
    expect(authorities).to.deep.equal(['93.184.216.34:443'])
    expect(dnsLookup).to.have.been.calledWith('good.example')
    socket.destroy()
  })
})
