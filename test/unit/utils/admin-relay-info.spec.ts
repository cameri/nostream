import chai from 'chai'
import Sinon from 'sinon'
import sinonChai from 'sinon-chai'

import { OperatorNotificationEventType } from '../../../src/@types/operator-notifications'
import { ValidationError } from '../../../src/utils/admin-moderation'
import { saveRelayInformationFromRequest } from '../../../src/utils/admin-relay-info'
import * as recordAdminAudit from '../../../src/utils/record-admin-audit'
import * as settingsConfig from '../../../src/utils/settings-config'

chai.use(sinonChai)

const { expect } = chai

describe('saveRelayInformationFromRequest', () => {
  let sandbox: Sinon.SinonSandbox
  let saveSettings: Sinon.SinonStub
  let audit: Sinon.SinonStub
  let enqueue: Sinon.SinonStub
  let validateSettings: Sinon.SinonStub
  let appendAuditLog: Sinon.SinonStub
  const request = { ip: '203.0.113.7' } as any

  beforeEach(() => {
    sandbox = Sinon.createSandbox()
    sandbox
      .stub(settingsConfig, 'withSettingsWriteLock')
      .callsFake(async (operation: () => unknown) => operation() as any)
    sandbox.stub(settingsConfig, 'loadUserSettings').returns({ info: { name: 'Old', description: 'kept' } } as any)
    sandbox.stub(settingsConfig, 'loadDefaults').returns({ info: { relay_url: 'wss://relay.example.com' } } as any)
    validateSettings = sandbox.stub(settingsConfig, 'validateSettings').returns([])
    saveSettings = sandbox.stub(settingsConfig, 'saveSettings')
    appendAuditLog = sandbox.stub(settingsConfig, 'appendSettingsAuditLog')
    audit = sandbox.stub(recordAdminAudit, 'recordAdminAuditFromRequest').resolves()
    enqueue = sandbox.stub().resolves()
  })

  afterEach(() => {
    sandbox.restore()
  })

  it('writes the one field, keeps the rest of the section, and records and announces the change', async () => {
    await saveRelayInformationFromRequest('name', 'New', request, { enqueue } as any, { source: 'nip86' })

    expect(saveSettings).to.have.been.calledOnceWithExactly({ info: { name: 'New', description: 'kept' } })
    expect(audit).to.have.been.calledOnceWithExactly('settings.updated', request, {
      changes: [{ path: 'info.name', reload: 'hot-reload' }],
      source: 'nip86',
    })
    expect(enqueue).to.have.been.calledOnceWithExactly(OperatorNotificationEventType.SETTINGS_CHANGED, {
      changes: [{ path: 'info.name', reload: 'hot-reload' }],
      remoteAddress: '203.0.113.7',
    })
  })

  it('refuses a change that makes the settings invalid, and saves and records nothing', async () => {
    validateSettings.returns([{ path: 'info.name', message: 'name is required' }])

    let thrown: unknown
    try {
      await saveRelayInformationFromRequest('name', '', request, { enqueue } as any)
    } catch (error) {
      thrown = error
    }

    expect(thrown).to.be.instanceOf(ValidationError)
    expect((thrown as ValidationError).issues).to.deep.equal([{ path: 'info.name', message: 'name is required' }])
    expect(saveSettings).not.to.have.been.called
    expect(audit).not.to.have.been.called
    expect(enqueue).not.to.have.been.called
  })

  it('still records the change and announces it when the settings audit log cannot be written', async () => {
    appendAuditLog.throws(new Error('disk is full'))

    await saveRelayInformationFromRequest('description', 'About', request, { enqueue } as any)

    expect(saveSettings).to.have.been.calledOnce
    expect(audit).to.have.been.calledOnce
    expect(enqueue).to.have.been.calledOnce
  })

  it('still succeeds when the notification cannot be queued, because the change is already saved', async () => {
    enqueue.rejects(new Error('outbox is down'))

    await saveRelayInformationFromRequest('icon', 'https://example.com/icon.png', request, { enqueue } as any)

    expect(saveSettings).to.have.been.calledOnce
    expect(audit).to.have.been.calledOnce
  })
})
