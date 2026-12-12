import chai from 'chai'
import Sinon from 'sinon'
import sinonChai from 'sinon-chai'

import * as settingsFactory from '../../../../src/factories/settings-factory'
import { rateLimiterMiddleware } from '../../../../src/handlers/request-handlers/rate-limiter-middleware'

chai.use(sinonChai)

const { expect } = chai

describe('rateLimiterMiddleware', () => {
  let sandbox: Sinon.SinonSandbox
  let response: { destroy: Sinon.SinonStub }
  let next: Sinon.SinonStub

  const request = (address: string) => ({ headers: {}, socket: { remoteAddress: address } }) as any

  beforeEach(() => {
    sandbox = Sinon.createSandbox()
    response = { destroy: sandbox.stub() }
    next = sandbox.stub()
  })

  afterEach(() => {
    sandbox.restore()
  })

  it('drops the request of a blocked address', async () => {
    sandbox.stub(settingsFactory, 'createSettings').returns({
      network: { remoteIpHeader: '' },
      limits: { connection: { ipBlacklist: ['203.0.113.7'] } },
    } as any)

    await rateLimiterMiddleware(request('203.0.113.7'), response as any, next)

    expect(response.destroy).to.have.been.calledOnce
    expect(next).not.to.have.been.called
  })

  it('lets the request of any other address through', async () => {
    sandbox.stub(settingsFactory, 'createSettings').returns({
      network: { remoteIpHeader: '' },
      limits: { connection: { ipBlacklist: ['203.0.113.7'] } },
    } as any)

    await rateLimiterMiddleware(request('203.0.113.8'), response as any, next)

    expect(next).to.have.been.calledOnce
    expect(response.destroy).not.to.have.been.called
  })
})
