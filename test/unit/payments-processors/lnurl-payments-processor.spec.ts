import { createServer, Server } from 'node:http'
import { AddressInfo } from 'node:net'

import axios from 'axios'
import chai from 'chai'
import chaiAsPromised from 'chai-as-promised'
import sinon from 'sinon'
import sinonChai from 'sinon-chai'

import { InvoiceStatus, InvoiceUnit, LnurlInvoice } from '../../../src/@types/invoice'
import { LnurlPaymentsProcessor } from '../../../src/payments-processors/lnurl-payments-processor'

chai.use(sinonChai)
chai.use(chaiAsPromised)

const { expect } = chai

const PUBKEY = 'd'.repeat(64)

describe('LnurlPaymentsProcessor', () => {
  const settings = () =>
    ({ paymentsProcessors: { lnurl: { invoiceURL: 'https://pay.example.com/lnurlp/relay' } } }) as any

  const makeProcessor = (httpClient: any, currentSettings: () => any = settings) =>
    new LnurlPaymentsProcessor(httpClient, currentSettings)

  describe('createInvoice', () => {
    const callbackResponse = {
      data: { pr: 'lnbc210n1lnurl', verify: 'https://pay.example.com/verify/abc' },
    }

    it('asks the callback of the configured pay url for an invoice of the amount in msats', async () => {
      const httpClient = { get: sinon.stub().resolves(callbackResponse) }

      await makeProcessor(httpClient).createInvoice({ amount: 21000n, description: 'Admission', requestId: PUBKEY })

      expect(httpClient.get).to.have.been.calledOnceWithExactly(
        'https://pay.example.com/lnurlp/relay/callback?amount=21000&comment=Admission',
      )
    })

    it('maps the callback response to a pending invoice in msats with its verify url', async () => {
      const httpClient = { get: sinon.stub().resolves(callbackResponse) }
      const before = Date.now()

      const invoice = await makeProcessor(httpClient).createInvoice({
        amount: 21000n,
        description: 'Admission',
        requestId: PUBKEY,
      })

      expect(invoice.id).to.match(/^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/)
      expect(invoice.pubkey).to.equal(PUBKEY)
      expect(invoice.bolt11).to.equal('lnbc210n1lnurl')
      expect(invoice.amountRequested).to.equal(21000n)
      expect(invoice.description).to.equal('Admission')
      expect(invoice.unit).to.equal(InvoiceUnit.MSATS)
      expect(invoice.status).to.equal(InvoiceStatus.PENDING)
      expect(invoice.verifyURL).to.equal('https://pay.example.com/verify/abc')
      expect(invoice.expiresAt).to.equal(null)
      expect(invoice.confirmedAt).to.equal(null)
      expect(invoice.createdAt.getTime()).to.be.within(before, Date.now())
    })

    it('gives every invoice its own id, since the provider does not', async () => {
      const httpClient = { get: sinon.stub().resolves(callbackResponse) }
      const processor = makeProcessor(httpClient)

      const first = await processor.createInvoice({ amount: 1000n, description: 'd', requestId: PUBKEY })
      const second = await processor.createInvoice({ amount: 1000n, description: 'd', requestId: PUBKEY })

      expect(first.id).to.not.equal(second.id)
    })

    it('rethrows when the provider is unavailable, so no invoice is recorded', async () => {
      const httpClient = { get: sinon.stub().rejects(new Error('503 service unavailable')) }

      await expect(
        makeProcessor(httpClient).createInvoice({ amount: 21000n, description: 'd', requestId: PUBKEY }),
      ).to.be.rejectedWith('503 service unavailable')
    })
  })

  describe('getInvoice', () => {
    const lnurlInvoice = { id: 'invoice-id', verifyURL: 'https://pay.example.com/verify/abc' } as LnurlInvoice

    it('asks the verify url of the invoice whether it was paid', async () => {
      const httpClient = { get: sinon.stub().resolves({ data: { settled: false } }) }

      await makeProcessor(httpClient).getInvoice(lnurlInvoice)

      expect(httpClient.get).to.have.been.calledOnce
      expect(httpClient.get.firstCall.args[0]).to.equal('https://pay.example.com/verify/abc')
    })

    it('reports a settled invoice as completed, confirmed now', async () => {
      const httpClient = { get: sinon.stub().resolves({ data: { settled: true } }) }
      const before = Date.now()

      const result = await makeProcessor(httpClient).getInvoice(lnurlInvoice)

      expect(result.id).to.equal('invoice-id')
      expect(result.status).to.equal(InvoiceStatus.COMPLETED)
      expect(result.confirmedAt!.getTime()).to.be.within(before, Date.now())
    })

    it('reports an unsettled invoice as pending and unconfirmed', async () => {
      const httpClient = { get: sinon.stub().resolves({ data: { settled: false } }) }

      const result = await makeProcessor(httpClient).getInvoice(lnurlInvoice)

      expect(result.status).to.equal(InvoiceStatus.PENDING)
      expect(result.confirmedAt).to.equal(undefined)
    })

    it('does not report an invoice as paid when the answer has no settled field', async () => {
      const httpClient = { get: sinon.stub().resolves({ data: {} }) }

      expect((await makeProcessor(httpClient).getInvoice(lnurlInvoice)).status).to.equal(InvoiceStatus.PENDING)
    })

    it('rethrows when the provider is unavailable', async () => {
      const httpClient = { get: sinon.stub().rejects(new Error('ETIMEDOUT')) }

      await expect(makeProcessor(httpClient).getInvoice(lnurlInvoice)).to.be.rejectedWith('ETIMEDOUT')
    })
    describe('the verify url', () => {
      const askedAbout = (verifyURL: string | undefined, currentSettings?: () => any) => {
        const httpClient = { get: sinon.stub().resolves({ data: { settled: false } }) }
        const result = makeProcessor(httpClient, currentSettings).getInvoice({
          id: 'invoice-id',
          verifyURL,
        } as LnurlInvoice)
        return { httpClient, result }
      }

      it('is requested as given on the origin of the configured invoice url, without following a redirect', async () => {
        const { httpClient, result } = askedAbout('https://pay.example.com/verify/abc')

        await result

        expect(httpClient.get.firstCall.args[1]).to.deep.equal({ maxRedirects: 0 })
      })

      it('may be on a private network when the configured invoice url is', async () => {
        const privateSettings = () => ({ paymentsProcessors: { lnurl: { invoiceURL: 'http://lnbits:5000/lnurlp/x' } } })
        const { httpClient, result } = askedAbout('http://lnbits:5000/api/v1/lnurlp/verify/abc', privateSettings)

        await result

        expect(httpClient.get).to.have.been.calledOnce
      })

      it('is resolved by the relay, with no redirect and no proxy, on any other origin', async () => {
        const { httpClient, result } = askedAbout('https://other.example.org/verify/abc')

        await result

        const config = httpClient.get.firstCall.args[1]
        expect(config.maxRedirects).to.equal(0)
        expect(config.proxy).to.equal(false)
        expect(config.lookup).to.be.a('function')
      })

      it('is not on the invoice url origin when only the port differs', async () => {
        const { httpClient, result } = askedAbout('https://pay.example.com:8443/verify/abc')

        await result

        expect(httpClient.get.firstCall.args[1].lookup).to.be.a('function')
      })

      it('makes the lookup refuse a host that resolves to a private address', async () => {
        const { httpClient, result } = askedAbout('https://other.example.org/verify/abc')
        await result

        await expect(httpClient.get.firstCall.args[1].lookup('localhost', {})).to.be.rejectedWith(
          'resolving to a private address',
        )
      })

      for (const verifyURL of [
        'http://127.0.0.1/verify',
        'http://127.0.0.1:8080/admin',
        'http://10.0.0.5/verify',
        'http://192.168.1.1/verify',
        'http://169.254.169.254/latest/meta-data/',
        'http://[::1]/verify',
        'http://[::ffff:127.0.0.1]/verify',
        'http://0.0.0.0/verify',
      ]) {
        it(`refuses ${verifyURL} without requesting it`, async () => {
          const { httpClient, result } = askedAbout(verifyURL)

          await expect(result).to.be.rejectedWith('refused LNURL verify URL')
          expect(httpClient.get).not.to.have.been.called
        })
      }

      for (const verifyURL of ['file:///etc/passwd', 'ftp://other.example.org/verify', 'not a url', '', undefined]) {
        it(`refuses ${JSON.stringify(verifyURL)} without requesting it`, async () => {
          const { httpClient, result } = askedAbout(verifyURL)

          await expect(result).to.be.rejectedWith('refused LNURL verify URL')
          expect(httpClient.get).not.to.have.been.called
        })
      }
    })

    describe('with a real http client', () => {
      let server: Server
      let hits: string[]
      let port: number

      beforeEach(async () => {
        hits = []
        server = createServer((request, response) => {
          hits.push(request.url as string)
          if (request.url === '/redirect') {
            response.writeHead(302, { location: '/target' })
            return response.end()
          }
          response.writeHead(200, { 'content-type': 'application/json' })
          response.end(JSON.stringify({ settled: true }))
        })
        await new Promise<void>((resolve) => server.listen(0, '127.0.0.1', resolve))
        port = (server.address() as AddressInfo).port
      })

      afterEach(() => {
        server.close()
      })

      const poll = (verifyURL: string, invoiceURL: string) =>
        makeProcessor(axios.create(), () => ({ paymentsProcessors: { lnurl: { invoiceURL } } })).getInvoice({
          id: 'invoice-id',
          verifyURL,
        } as LnurlInvoice)

      it('reaches a verify url on the origin of the invoice url', async () => {
        const result = await poll(`http://127.0.0.1:${port}/verify`, `http://127.0.0.1:${port}/lnurlp/x`)

        expect(result.status).to.equal(InvoiceStatus.COMPLETED)
        expect(hits).to.deep.equal(['/verify'])
      })

      it('does not follow a redirect, even from the origin of the invoice url', async () => {
        await expect(poll(`http://127.0.0.1:${port}/redirect`, `http://127.0.0.1:${port}/lnurlp/x`)).to.be.rejected

        expect(hits).to.deep.equal(['/redirect'])
      })

      it('never connects to a host that resolves to loopback on another origin', async () => {
        await expect(
          poll(`http://localhost:${port}/verify`, 'https://pay.example.com/lnurlp/relay'),
        ).to.be.rejectedWith('resolving to a private address')

        expect(hits).to.deep.equal([])
      })
    })
  })
})
