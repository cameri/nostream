import axios from 'axios'
import { expect } from 'chai'
import Sinon from 'sinon'

import { createOpenNodePaymentsProcessor } from '../../../../src/factories/payments-processors/opennode-payments-processor-factory'
import { loadDefaults } from '../../../../src/utils/settings-config'

describe('createOpenNodePaymentsProcessor', () => {
  it('sends requests to a valid https URL with the default baseURL', () => {
    const originalKey = process.env.OPENNODE_API_KEY
    process.env.OPENNODE_API_KEY = 'invoice-key'
    const create = Sinon.stub(axios, 'create').returns({} as any)

    try {
      const settings = loadDefaults()
      const opennode = settings.paymentsProcessors?.opennode
      if (!opennode) {
        throw new Error('default settings have no opennode section')
      }
      opennode.callbackBaseURL = 'https://relay.example.com/callbacks/opennode'

      createOpenNodePaymentsProcessor(settings)

      const { baseURL } = create.firstCall.args[0] as { baseURL: string }
      expect(new URL(baseURL).origin).to.equal('https://api.opennode.com')
    } finally {
      create.restore()
      if (originalKey === undefined) {
        delete process.env.OPENNODE_API_KEY
      } else {
        process.env.OPENNODE_API_KEY = originalKey
      }
    }
  })
})
