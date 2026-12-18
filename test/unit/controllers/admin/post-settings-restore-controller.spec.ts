import chai from 'chai'
import Sinon from 'sinon'
import sinonChai from 'sinon-chai'

import * as recordAdminAudit from '../../../../src/utils/record-admin-audit'
import * as settingsConfig from '../../../../src/utils/settings-config'

// eslint-disable-next-line @typescript-eslint/no-var-requires
const {
  PostAdminSettingsRestoreController,
} = require('../../../../src/controllers/admin/post-settings-restore-controller')

chai.use(sinonChai)

const { expect } = chai

describe('PostAdminSettingsRestoreController', () => {
  let sandbox: Sinon.SinonSandbox
  let response: { status: Sinon.SinonStub; setHeader: Sinon.SinonStub; send: Sinon.SinonStub }
  let request: Record<string, unknown>

  beforeEach(() => {
    sandbox = Sinon.createSandbox()
    response = {
      status: sandbox.stub().returnsThis(),
      setHeader: sandbox.stub().returnsThis(),
      send: sandbox.stub().returnsThis(),
    }
    request = { body: { filename: 'settings.backup.yaml' }, ip: '127.0.0.1' }

    sandbox.stub(settingsConfig, 'restoreSettingsBackup').resolves()
    sandbox.stub(settingsConfig, 'appendSettingsAuditLog')
    sandbox.stub(recordAdminAudit, 'recordAdminAuditFromRequest').resolves()
  })

  afterEach(() => {
    sandbox.restore()
  })

  it('restores the backup and answers 200', async () => {
    await new PostAdminSettingsRestoreController().handleRequest(request as any, response as any)

    expect(settingsConfig.restoreSettingsBackup).to.have.been.calledOnceWithExactly('settings.backup.yaml')
    expect(settingsConfig.appendSettingsAuditLog).to.have.been.calledOnce
    expect(response.status).to.have.been.calledOnceWithExactly(200)
  })

  it('still answers 200 when the audit log write fails after the restore', async () => {
    ;(settingsConfig.appendSettingsAuditLog as Sinon.SinonStub).throws(new Error('disk full'))

    await new PostAdminSettingsRestoreController().handleRequest(request as any, response as any)

    expect(settingsConfig.restoreSettingsBackup).to.have.been.calledOnce
    expect(recordAdminAudit.recordAdminAuditFromRequest).to.have.been.calledOnce
    expect(response.status).to.have.been.calledOnceWithExactly(200)
    expect(response.send.firstCall.args[0]).to.deep.equal({ ok: true, filename: 'settings.backup.yaml' })
  })

  it('answers 400 when the restore itself fails', async () => {
    ;(settingsConfig.restoreSettingsBackup as Sinon.SinonStub).rejects(new Error('Backup not found'))

    await new PostAdminSettingsRestoreController().handleRequest(request as any, response as any)

    expect(settingsConfig.appendSettingsAuditLog).to.not.have.been.called
    expect(response.status).to.have.been.calledOnceWithExactly(400)
    expect(response.send).to.have.been.calledOnceWithExactly({ error: 'Backup not found' })
  })
})
