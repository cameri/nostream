import chai from 'chai'
import Sinon from 'sinon'
import sinonChai from 'sinon-chai'

import { PostNip86Controller } from '../../../../src/controllers/nip86/post-nip86-controller'
import * as databaseClient from '../../../../src/database/client'
import { createPostNip86Controller } from '../../../../src/factories/controllers/post-nip86-controller-factory'

chai.use(sinonChai)

const { expect } = chai

describe('post-nip86-controller factory', () => {
  afterEach(() => {
    Sinon.restore()
  })

  it('creates the controller on the master database', () => {
    const getMasterDbClient = Sinon.stub(databaseClient, 'getMasterDbClient').returns(Sinon.stub() as any)

    Sinon.stub(databaseClient, 'getReadReplicaDbClient').returns(Sinon.stub() as any)

    expect(createPostNip86Controller()).to.be.instanceOf(PostNip86Controller)
    expect(getMasterDbClient).to.have.been.calledOnce
  })
})
