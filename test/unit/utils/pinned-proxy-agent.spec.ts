import dns from 'node:dns'
import { AddressInfo, createServer, Server, Socket } from 'node:net'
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
    expect(tlsConnect.firstCall.args[0].host).to.equal(undefined)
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
      `could not reach proxy ${new URL(url).host}`,
    )
  })

  it('rejects a proxy URL that is not http or https', () => {
    expect(() => new PinnedProxyAgent('socks5://127.0.0.1:1080', 'NIP-05')).to.throw('unsupported proxy protocol')
  })
})
