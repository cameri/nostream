import axios from 'axios'
import chai from 'chai'
import Sinon from 'sinon'
import sinonChai from 'sinon-chai'

import { Settings } from '../../../../src/@types/settings'
import {
  LNBITS_REQUEST_TIMEOUT_MS,
  createLNbitsPaymentProcessor,
} from '../../../../src/factories/payments-processors/lnbits-payments-processor-factory'

chai.use(sinonChai)
const { expect } = chai

describe('createLNbitsPaymentProcessor', () => {
  it('bounds LNbits requests so a stalled lookup cannot hold recovery', () => {
    const originalKey = process.env.LNBITS_API_KEY
    process.env.LNBITS_API_KEY = 'invoice-key'
    const create = Sinon.stub(axios, 'create').returns({} as any)

    try {
      createLNbitsPaymentProcessor({
        paymentsProcessors: {
          lnbits: {
            baseURL: 'https://lnbits.example.com',
            callbackBaseURL: 'https://relay.example.com/callback',
          },
        },
      } as Settings)

      expect(create).to.have.been.calledOnceWith(Sinon.match({ timeout: LNBITS_REQUEST_TIMEOUT_MS }))
    } finally {
      create.restore()
      if (originalKey === undefined) {
        delete process.env.LNBITS_API_KEY
      } else {
        process.env.LNBITS_API_KEY = originalKey
      }
    }
  })
})
