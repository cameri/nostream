import chai from 'chai'
import Sinon from 'sinon'
import sinonChai from 'sinon-chai'

import { PostNip86Controller } from '../../../../src/controllers/nip86/post-nip86-controller'
import * as adminModerationPersist from '../../../../src/utils/admin-moderation-persist'

chai.use(sinonChai)

const { expect } = chai

const PUBKEY = 'a'.repeat(64)

describe('PostNip86Controller', () => {
  let sandbox: Sinon.SinonSandbox
  let response: { status: Sinon.SinonStub; setHeader: Sinon.SinonStub; send: Sinon.SinonStub }

  beforeEach(() => {
    sandbox = Sinon.createSandbox()
    response = { status: sandbox.stub(), setHeader: sandbox.stub(), send: sandbox.stub() }
    response.status.returns(response)
    response.setHeader.returns(response)
  })

  afterEach(() => {
    sandbox.restore()
  })

  const handle = (body: unknown) =>
    new PostNip86Controller({ enqueue: sandbox.stub().resolves() } as any, {} as any).handleRequest(
      { body, ip: '127.0.0.1' } as any,
      response as any,
    )

  it('answers 400 for a body that is not a method and its params', async () => {
    await handle({ method: 'banpubkey' })

    expect(response.status).to.have.been.calledOnceWithExactly(400)
  })

  it('answers 400 when the request has no body at all', async () => {
    await handle(undefined)

    expect(response.status).to.have.been.calledOnceWithExactly(400)
  })

  it('answers the error of a request it cannot serve with a 200', async () => {
    await handle({ method: 'nosuchmethod', params: [] })

    expect(response.status).to.have.been.calledOnceWithExactly(200)
    expect(response.send.firstCall.args[0]).to.deep.equal({ error: 'unsupported method: nosuchmethod' })
  })

  it('does not answer for a failure that is not the fault of the request, so the error handler sees it', async () => {
    sandbox
      .stub(adminModerationPersist, 'saveModerationLimitsFromRequest')
      .rejects(new Error('settings file is locked'))

    let thrown: unknown
    try {
      await handle({ method: 'banpubkey', params: [PUBKEY] })
    } catch (error) {
      thrown = error
    }

    expect(thrown).to.be.instanceOf(Error)
    expect((thrown as Error).message).to.equal('settings file is locked')
    expect(response.send).not.to.have.been.called
  })
})
