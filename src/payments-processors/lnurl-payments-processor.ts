import { Agent as HttpAgent } from 'node:http'
import { Agent as HttpsAgent } from 'node:https'
import { isIP } from 'node:net'

import { AxiosInstance, AxiosRequestConfig } from 'axios'
import { Factory } from '../@types/base'

import { CreateInvoiceRequest, GetInvoiceResponse, IPaymentsProcessor } from '../@types/clients'
import { InvoiceStatus, InvoiceUnit, LnurlInvoice } from '../@types/invoice'
import { createLogger } from '../factories/logger-factory'
import { randomUUID } from 'crypto'
import { createSafeLookup, isBlockedAddress } from '../utils/safe-lookup'
import { Settings } from '../@types/settings'

const logger = createLogger('lnurl-payments-processor')

const verifyLookup = createSafeLookup('LNURL verify')
// Own agents: with NODE_USE_ENV_PROXY the global agent goes through a proxy, which resolves the host itself and skips
// verifyLookup.
const verifyHttpAgent = new HttpAgent()
const verifyHttpsAgent = new HttpsAgent()

export class LnurlPaymentsProcessor implements IPaymentsProcessor {
  public constructor(
    private httpClient: AxiosInstance,
    private settings: Factory<Settings>,
  ) {}

  // The verify URL comes from the provider's answer to an invoice request, so it is not an address the operator chose.
  // It is requested as given when it is on the origin of the configured invoiceURL, which is what a self-hosted
  // provider on a private network needs. Anywhere else the host is resolved here and a private, loopback or
  // link-local address is refused. No redirect is followed, since its target would be unchecked.
  private verifyRequestConfig(verifyURL: string | undefined): AxiosRequestConfig {
    let target: URL
    try {
      target = new URL(verifyURL ?? '')
    } catch {
      throw new Error('refused LNURL verify URL: it is not a valid URL')
    }
    if (target.protocol !== 'http:' && target.protocol !== 'https:') {
      throw new Error(`refused LNURL verify URL: unsupported protocol ${target.protocol}`)
    }

    if (target.origin === this.invoiceOrigin()) {
      return { maxRedirects: 0 }
    }

    // Node does not call `lookup` for an IP literal, so it is checked here.
    const host = target.hostname.replace(/^\[|\]$/g, '')
    if (isIP(host) && isBlockedAddress(host)) {
      throw new Error(`refused LNURL verify URL: ${target.hostname} is a private address`)
    }

    return {
      maxRedirects: 0,
      proxy: false,
      lookup: verifyLookup,
      httpAgent: verifyHttpAgent,
      httpsAgent: verifyHttpsAgent,
    }
  }

  private invoiceOrigin(): string | undefined {
    try {
      return new URL(this.settings().paymentsProcessors?.lnurl?.invoiceURL ?? '').origin
    } catch {
      return undefined
    }
  }

  public async getInvoice(invoice: LnurlInvoice): Promise<GetInvoiceResponse> {
    logger('get invoice: %s', invoice.id)

    try {
      const response = await this.httpClient.get(invoice.verifyURL, this.verifyRequestConfig(invoice.verifyURL))

      return {
        id: invoice.id,
        confirmedAt: response.data.settled ? new Date() : undefined,
        status: response.data.settled ? InvoiceStatus.COMPLETED : InvoiceStatus.PENDING,
      }
    } catch (error) {
      logger.error(`Unable to get invoice ${invoice.id}. Reason:`, error)

      throw error
    }
  }

  public async createInvoice(request: CreateInvoiceRequest): Promise<any> {
    logger('create invoice: %o', request)
    const { amount: amountMsats, description, requestId } = request

    try {
      const response = await this.httpClient.get(
        `${this.settings().paymentsProcessors?.lnurl?.invoiceURL}/callback?amount=${amountMsats}&comment=${description}`,
      )

      const result = {
        id: randomUUID(),
        pubkey: requestId,
        bolt11: response.data.pr,
        amountRequested: amountMsats,
        description,
        unit: InvoiceUnit.MSATS,
        status: InvoiceStatus.PENDING,
        expiresAt: null,
        confirmedAt: null,
        createdAt: new Date(),
        verifyURL: response.data.verify,
      }

      logger('result: %o', result)

      return result
    } catch (error) {
      logger.error('Unable to request invoice. Reason:', error.message)

      throw error
    }
  }
}
