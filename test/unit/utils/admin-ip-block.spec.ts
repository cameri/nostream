import chai from 'chai'
import Sinon from 'sinon'
import sinonChai from 'sinon-chai'

import { OperatorNotificationEventType } from '../../../src/@types/operator-notifications'
import { ValidationError } from '../../../src/utils/admin-moderation'
import { readBlockedIps, saveBlockedIpsFromRequest } from '../../../src/utils/admin-ip-block'
import * as recordAdminAudit from '../../../src/utils/record-admin-audit'
import * as settingsConfig from '../../../src/utils/settings-config'

chai.use(sinonChai)

const { expect } = chai

describe('admin IP block list', () => {
  let sandbox: Sinon.SinonSandbox
  let saveSettings: Sinon.SinonStub
  let audit: Sinon.SinonStub
  let enqueue: Sinon.SinonStub
  let validateSettings: Sinon.SinonStub
  let appendAuditLog: Sinon.SinonStub
  const request = { ip: '203.0.113.7' } as any
  const changes = [{ path: 'limits.connection.ipBlacklist', reload: 'hot-reload' }]

  beforeEach(() => {
    sandbox = Sinon.createSandbox()
    sandbox
      .stub(settingsConfig, 'withSettingsWriteLock')
      .callsFake(async (operation: () => unknown) => operation() as any)
    sandbox.stub(settingsConfig, 'loadUserSettings').returns({
      limits: { connection: { rateLimits: [{ period: 1000, rate: 1 }], ipBlacklist: ['198.51.100.1'] } },
    } as any)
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

  it('reads the list from the merged settings, as a copy', () => {
    const merged = { limits: { connection: { ipBlacklist: ['198.51.100.1'] } } }
    sandbox.stub(settingsConfig, 'loadMergedSettings').returns(merged as any)

    const list = readBlockedIps()
    list.push('203.0.113.9')

    expect(list).to.deep.equal(['198.51.100.1', '203.0.113.9'])
    expect(merged.limits.connection.ipBlacklist).to.deep.equal(['198.51.100.1'])
  })

  it('saves the changed list, keeps the rest of the connection limits, and records and announces the change', async () => {
    await saveBlockedIpsFromRequest((current) => [...current, '203.0.113.9'], request, { enqueue } as any, {
      source: 'nip86',
    })

    expect(saveSettings).to.have.been.calledOnceWithExactly({
      limits: {
        connection: { rateLimits: [{ period: 1000, rate: 1 }], ipBlacklist: ['198.51.100.1', '203.0.113.9'] },
      },
    })
    expect(audit).to.have.been.calledOnceWithExactly('moderation.action', request, { changes, source: 'nip86' })
    expect(enqueue).to.have.been.calledOnceWithExactly(OperatorNotificationEventType.SETTINGS_CHANGED, {
      changes,
      remoteAddress: '203.0.113.7',
    })
  })

  it('refuses a change that makes the settings invalid, and saves and records nothing', async () => {
    validateSettings.returns([{ path: 'limits.connection.ipBlacklist', message: 'invalid' }])

    let thrown: unknown
    try {
      await saveBlockedIpsFromRequest((current) => current, request, { enqueue } as any)
    } catch (error) {
      thrown = error
    }

    expect(thrown).to.be.instanceOf(ValidationError)
    expect(saveSettings).not.to.have.been.called
    expect(audit).not.to.have.been.called
    expect(enqueue).not.to.have.been.called
  })

  it('still records the change and announces it when the settings audit log cannot be written', async () => {
    appendAuditLog.throws(new Error('disk is full'))

    await saveBlockedIpsFromRequest((current) => current, request, { enqueue } as any)

    expect(saveSettings).to.have.been.calledOnce
    expect(audit).to.have.been.calledOnce
    expect(enqueue).to.have.been.calledOnce
  })

  it('still succeeds when the notification cannot be queued, because the change is already saved', async () => {
    enqueue.rejects(new Error('outbox is down'))

    await saveBlockedIpsFromRequest((current) => current, request, { enqueue } as any)

    expect(saveSettings).to.have.been.calledOnce
    expect(audit).to.have.been.calledOnce
  })
})
