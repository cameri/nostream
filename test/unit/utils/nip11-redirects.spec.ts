import dns from 'node:dns'
import axios from 'axios'
import chai from 'chai'
import Sinon from 'sinon'

import {
  assertSafeNip11Target,
  fetchNip11Document,
  isNip11FetchTargetSafe,
} from '../../../src/utils/relay-probe/nip11-probe'

const { expect } = chai

const PUBLIC_ADDRESSES = [
  { address: '2606:4700::1', family: 6 },
  { address: '8.8.8.8', family: 4 },
]

const FETCH_OPTIONS = { timeoutMs: 1000, maxContentBytes: 4096 }

const captureError = (promise: Promise<unknown>) =>
  promise.then(
    () => undefined,
    (error: Error) => error,
  )

describe('NIP-11 redirect safety', () => {
  const sandbox = Sinon.createSandbox()
  let dnsLookup: Sinon.SinonStub
  let axiosGetStub: Sinon.SinonStub

  beforeEach(() => {
    dnsLookup = sandbox.stub(dns.promises, 'lookup') as Sinon.SinonStub
    dnsLookup.callsFake(async () => PUBLIC_ADDRESSES)
    axiosGetStub = sandbox.stub(axios, 'get')
  })

  afterEach(() => {
    sandbox.restore()
  })

  it('judges IP literals against the shared blocklist', () => {
    for (const host of ['100.64.0.1', '192.0.0.1', '198.18.0.1', '203.0.113.1']) {
      expect(isNip11FetchTargetSafe(`http://${host}/`), host).to.equal(false)
    }

    expect(isNip11FetchTargetSafe('http://8.8.8.8/')).to.equal(true)
  })

  it('resolves a hostname before requesting it', async () => {
    dnsLookup.withArgs('evil.example').callsFake(async () => [{ address: '127.0.0.1', family: 4 }])

    const error = await captureError(assertSafeNip11Target('https://evil.example/'))

    expect(error?.message).to.include('evil.example resolving to a private address')
    expect(axiosGetStub.callCount).to.equal(0)
  })

  it('bounds a stalled DNS lookup by the fetch timeout', async () => {
    dnsLookup.callsFake(() => new Promise(() => {}))

    const error = await captureError(
      fetchNip11Document('https://slow.example/', { timeoutMs: 20, maxContentBytes: 4096 }),
    )

    expect(error?.message).to.include('timed out after 20ms')
    expect(axiosGetStub.callCount).to.equal(0)
  })

  it('does not start a DNS lookup after the budget expires', async () => {
    dnsLookup.callsFake(() => Promise.reject(new Error('late DNS failure')))

    const error = await captureError(
      fetchNip11Document('https://slow.example/', { timeoutMs: 0, maxContentBytes: 4096 }),
    )

    expect(error?.message).to.include('timed out after 0ms')
    expect(dnsLookup.callCount).to.equal(0)
    expect(axiosGetStub.callCount).to.equal(0)
  })

  it('bounds a stalled request by the fetch timeout', async () => {
    axiosGetStub.callsFake(
      (_url: string, config: { signal: AbortSignal }) =>
        new Promise((_resolve, reject) => {
          config.signal.addEventListener('abort', () => reject(new Error('aborted')))
        }),
    )

    const error = await captureError(
      fetchNip11Document('https://slow.example/', { timeoutMs: 20, maxContentBytes: 4096 }),
    )

    expect(error?.message).to.include('timed out after 20ms')
    expect(axiosGetStub.callCount).to.equal(1)
  })

  it('refuses a redirect whose hostname resolves to a private address', async () => {
    dnsLookup.withArgs('internal.example').callsFake(async () => [{ address: '192.168.1.10', family: 4 }])
    axiosGetStub.onFirstCall().resolves({
      status: 302,
      headers: { location: 'https://internal.example/' },
    })

    const error = await captureError(fetchNip11Document('https://first.example/', FETCH_OPTIONS))

    expect(error?.message).to.include('internal.example resolving to a private address')
    expect(axiosGetStub.callCount).to.equal(1)
    expect(axiosGetStub.firstCall.args[1]).to.include({ maxRedirects: 0 })
  })

  it('refuses a redirect to an address in a blocked range', async () => {
    axiosGetStub.onFirstCall().resolves({
      status: 302,
      headers: { location: 'http://100.64.0.1/' },
    })

    const error = await captureError(fetchNip11Document('https://first.example/', FETCH_OPTIONS))

    expect(error?.message).to.include('refused unsafe NIP-11 fetch target')
    expect(axiosGetStub.callCount).to.equal(1)
  })

  it('follows one redirect to a public target', async () => {
    axiosGetStub.onFirstCall().resolves({
      status: 301,
      headers: { location: '/moved' },
    })
    axiosGetStub.onSecondCall().resolves({
      status: 200,
      headers: {},
      data: { name: 'relay' },
    })

    const document = await fetchNip11Document('https://first.example/base/', FETCH_OPTIONS)

    expect(document).to.deep.equal({ name: 'relay' })
    expect(axiosGetStub.firstCall.args[0]).to.equal('https://first.example/base/')
    expect(axiosGetStub.secondCall.args[0]).to.equal('https://first.example/moved')
  })

  it('stops after one redirect', async () => {
    axiosGetStub.resolves({
      status: 302,
      headers: { location: 'https://second.example/' },
    })

    const error = await captureError(fetchNip11Document('https://first.example/', FETCH_OPTIONS))

    expect(error?.message).to.include('exceeded the 1-redirect limit')
    expect(axiosGetStub.callCount).to.equal(2)
  })
})
