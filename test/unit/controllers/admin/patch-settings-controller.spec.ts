import chai from 'chai'
import Sinon from 'sinon'
import sinonChai from 'sinon-chai'

import * as recordAdminAudit from '../../../../src/utils/record-admin-audit'
import * as settingsConfig from '../../../../src/utils/settings-config'

// eslint-disable-next-line @typescript-eslint/no-var-requires
const { PatchAdminSettingsController } = require('../../../../src/controllers/admin/patch-settings-controller')

chai.use(sinonChai)

const { expect } = chai

const baseSettings = {
  payments: { enabled: false },
  info: { relay_url: 'wss://relay.example', name: 'test' },
}

describe('PatchAdminSettingsController settings write lock', () => {
  let sandbox: Sinon.SinonSandbox
  let outboxRepository: { enqueue: Sinon.SinonStub }
  let response: { status: Sinon.SinonStub; setHeader: Sinon.SinonStub; send: Sinon.SinonStub }
  let request: Record<string, unknown>

  beforeEach(() => {
    sandbox = Sinon.createSandbox()
    outboxRepository = { enqueue: sandbox.stub().resolves() }
    response = {
      status: sandbox.stub().returnsThis(),
      setHeader: sandbox.stub().returnsThis(),
      send: sandbox.stub().returnsThis(),
    }
    request = { body: { path: 'payments.enabled', value: true }, ip: '127.0.0.1' }

    sandbox.stub(settingsConfig, 'withSettingsWriteLock').callsFake(async (operation: () => unknown) => operation())
    sandbox.stub(settingsConfig, 'loadUserSettings').returns(baseSettings as any)
    sandbox.stub(settingsConfig, 'loadMergedSettings').returns(baseSettings as any)
    sandbox.stub(settingsConfig, 'loadDefaults').returns(baseSettings as any)
    sandbox.stub(settingsConfig, 'saveSettings')
    sandbox.stub(settingsConfig, 'appendSettingsAuditLog')
    sandbox.stub(settingsConfig, 'validatePathAgainstDefaults').returns([])
    sandbox.stub(settingsConfig, 'validateSettings').returns([])
    sandbox.stub(recordAdminAudit, 'recordAdminAuditFromRequest').resolves()
  })

  afterEach(() => {
    sandbox.restore()
  })

  it('re-reads and saves inside the settings write lock', async () => {
    const order: string[] = []
    ;(settingsConfig.withSettingsWriteLock as Sinon.SinonStub).callsFake(async (operation: () => unknown) => {
      order.push('lock:enter')
      try {
        return operation()
      } finally {
        order.push('lock:exit')
      }
    })
    ;(settingsConfig.loadUserSettings as Sinon.SinonStub).callsFake(() => {
      order.push('read')
      return baseSettings
    })
    ;(settingsConfig.loadMergedSettings as Sinon.SinonStub).callsFake(() => {
      order.push('merged')
      return baseSettings
    })
    ;(settingsConfig.saveSettings as Sinon.SinonStub).callsFake(() => {
      order.push('save')
    })

    const controller = new PatchAdminSettingsController(outboxRepository as any)
    await controller.handleRequest(request as any, response as any)

    // The read has to happen after the lock is acquired. Otherwise a ban written
    // by another worker between the read and the save would be overwritten.
    expect(order).to.deep.equal(['lock:enter', 'read', 'merged', 'save', 'lock:exit'])
    expect(response.status).to.have.been.calledOnceWithExactly(200)
  })

  it('keeps a moderation ban written before the lock is acquired', async () => {
    let stored = {
      payments: { enabled: false },
      limits: { event: { pubkey: { blacklist: [] as string[] } } },
      info: { relay_url: 'wss://relay.example', name: 'test' },
    }
    ;(settingsConfig.withSettingsWriteLock as Sinon.SinonStub).callsFake(async (operation: () => unknown) => {
      // Another worker bans a pubkey just before this writer gets the lock.
      stored = {
        ...stored,
        limits: { event: { pubkey: { blacklist: ['banned-pubkey'] } } },
      }
      return operation()
    })
    ;(settingsConfig.loadUserSettings as Sinon.SinonStub).callsFake(() => stored)
    ;(settingsConfig.loadMergedSettings as Sinon.SinonStub).callsFake(() => stored)
    ;(settingsConfig.saveSettings as Sinon.SinonStub).callsFake((next: typeof stored) => {
      stored = next
    })

    const controller = new PatchAdminSettingsController(outboxRepository as any)
    await controller.handleRequest(request as any, response as any)

    // The ordinary save must not revert the ban; it also applies its own change.
    expect(stored.limits.event.pubkey.blacklist).to.deep.equal(['banned-pubkey'])
    expect(stored.payments.enabled).to.equal(true)
  })

  it('never reads settings outside the lock', async () => {
    let locked = false
    const readsWhileLocked: boolean[] = []
    ;(settingsConfig.withSettingsWriteLock as Sinon.SinonStub).callsFake(async (operation: () => unknown) => {
      locked = true
      try {
        return operation()
      } finally {
        locked = false
      }
    })
    ;(settingsConfig.loadUserSettings as Sinon.SinonStub).callsFake(() => {
      readsWhileLocked.push(locked)
      return baseSettings
    })
    ;(settingsConfig.loadMergedSettings as Sinon.SinonStub).callsFake(() => {
      readsWhileLocked.push(locked)
      return baseSettings
    })

    const controller = new PatchAdminSettingsController(outboxRepository as any)
    await controller.handleRequest(request as any, response as any)

    expect(readsWhileLocked).to.deep.equal([true, true])
  })

  it('redacts a webhook url in the notification and the response when a parent path is replaced', async () => {
    const url = 'https://hooks.slack.com/services/T00/B00/xxxxx'
    request = {
      body: {
        path: 'admin.notifications',
        value: { targets: [{ id: 'slack-ops', type: 'slack', enabled: true, url }] },
      },
      ip: '127.0.0.1',
    }

    const controller = new PatchAdminSettingsController(outboxRepository as any)
    await controller.handleRequest(request as any, response as any)

    const [, payload] = outboxRepository.enqueue.firstCall.args
    expect(JSON.stringify(payload)).not.to.include(url)
    expect(payload.changes[0].value.targets[0].url).to.equal('***')
    expect(JSON.stringify(response.send.firstCall.args[0])).not.to.include(url)
  })

  it('redacts the webhook url when the replaced parent path has whitespace around it', async () => {
    const url = 'https://hooks.slack.com/services/T00/B00/xxxxx'
    request = {
      body: {
        path: ' admin.notifications',
        value: { targets: [{ id: 'slack-ops', type: 'slack', enabled: true, url }] },
      },
      ip: '127.0.0.1',
    }

    const controller = new PatchAdminSettingsController(outboxRepository as any)
    await controller.handleRequest(request as any, response as any)

    const [, payload] = outboxRepository.enqueue.firstCall.args
    expect(JSON.stringify(payload)).not.to.include(url)
    expect(JSON.stringify(response.send.firstCall.args[0])).not.to.include(url)
  })

  it('still answers 200 when the audit log write fails', async () => {
    ;(settingsConfig.appendSettingsAuditLog as Sinon.SinonStub).throws(new Error('disk full'))
    const controller = new PatchAdminSettingsController(outboxRepository as any)

    await controller.handleRequest(request as any, response as any)

    expect(settingsConfig.saveSettings).to.have.been.calledOnce
    expect(response.status).to.have.been.calledOnceWithExactly(200)
    expect(recordAdminAudit.recordAdminAuditFromRequest).to.have.been.calledOnce
    expect(outboxRepository.enqueue).to.have.been.calledOnce
  })

  it('does not save when merged validation fails', async () => {
    ;(settingsConfig.validateSettings as Sinon.SinonStub).returns([{ path: 'payments', message: 'bad' }])

    const controller = new PatchAdminSettingsController(outboxRepository as any)
    await controller.handleRequest(request as any, response as any)

    expect(response.status).to.have.been.calledOnceWithExactly(400)
    expect(response.send.firstCall.args[0]).to.deep.equal({
      error: 'Validation failed',
      issues: [{ path: 'payments', message: 'bad' }],
    })
    expect(settingsConfig.saveSettings).not.to.have.been.called
    expect(settingsConfig.appendSettingsAuditLog).not.to.have.been.called
    expect(outboxRepository.enqueue).not.to.have.been.called
  })

  it('reports an array index past the end of the stored array as a validation issue', async () => {
    request.body = { path: 'limits.event.content[3].maxLength', value: 500 }

    const controller = new PatchAdminSettingsController(outboxRepository as any)
    await controller.handleRequest(request as any, response as any)

    expect(response.status).to.have.been.calledOnceWithExactly(400)
    const body = response.send.firstCall.args[0]
    expect(body.error).to.equal('Validation failed')
    expect(body.issues).to.have.length(1)
    expect(body.issues[0].path).to.equal('limits.event.content[3].maxLength')
    expect(body.issues[0].message).to.include('append at index 0')
    expect(settingsConfig.saveSettings).not.to.have.been.called
    expect(outboxRepository.enqueue).not.to.have.been.called
  })

  it('saves the whole default array when one field of an entry the stored settings do not hold is changed', async () => {
    const content = [
      { description: 'kinds 0-10', maxLength: 100, kinds: [[0, 10]] },
      { description: 'kinds 11-39', maxLength: 200, kinds: [[11, 39]] },
    ]
    ;(settingsConfig.loadMergedSettings as Sinon.SinonStub).returns({ ...baseSettings, limits: { event: { content } } })
    ;(settingsConfig.loadDefaults as Sinon.SinonStub).returns({ ...baseSettings, limits: { event: { content } } })
    request.body = { path: 'limits.event.content[1].maxLength', value: 500 }

    const controller = new PatchAdminSettingsController(outboxRepository as any)
    await controller.handleRequest(request as any, response as any)

    expect(response.status).to.have.been.calledOnceWithExactly(200)
    const saved = (settingsConfig.saveSettings as Sinon.SinonStub).firstCall.args[0]
    expect(saved.limits.event.content).to.deep.equal([content[0], { ...content[1], maxLength: 500 }])
    expect(content[1].maxLength).to.equal(200)
  })

  it('saves a batch whose later change empties an array an earlier change wrote into', async () => {
    // The replay passed each path's final value, so `pubkey` arrived as `{ blacklist: [] }` and the
    // `blacklist[1]` write had no array left to append to: a valid batch answered 500.
    request.body = {
      changes: [
        { path: 'limits.event.pubkey', value: { blacklist: ['a.example'] } },
        { path: 'limits.event.pubkey.blacklist[1]', value: 'b.example' },
        { path: 'limits.event.pubkey.blacklist', value: [] },
      ],
    }

    const controller = new PatchAdminSettingsController(outboxRepository as any)
    await controller.handleRequest(request as any, response as any)

    expect(response.status).to.have.been.calledOnceWithExactly(200)
    const saved = (settingsConfig.saveSettings as Sinon.SinonStub).firstCall.args[0]
    expect(saved.limits.event.pubkey.blacklist).to.deep.equal([])
  })

  it('keeps copying the default array when an earlier change replaced its parent', async () => {
    const content = [
      { description: 'kinds 0-10', maxLength: 100, kinds: [[0, 10]] },
      { description: 'kinds 11-39', maxLength: 200, kinds: [[11, 39]] },
    ]
    ;(settingsConfig.loadMergedSettings as Sinon.SinonStub).returns({ ...baseSettings, limits: { event: { content } } })
    ;(settingsConfig.loadDefaults as Sinon.SinonStub).returns({ ...baseSettings, limits: { event: { content } } })
    request.body = {
      changes: [
        { path: 'limits.event', value: {} },
        { path: 'limits.event.content[1].maxLength', value: 500 },
      ],
    }

    const controller = new PatchAdminSettingsController(outboxRepository as any)
    await controller.handleRequest(request as any, response as any)

    expect(response.status).to.have.been.calledOnceWithExactly(200)
    const saved = (settingsConfig.saveSettings as Sinon.SinonStub).firstCall.args[0]
    expect(saved.limits.event.content).to.deep.equal([content[0], { ...content[1], maxLength: 500 }])
  })

  it('does not bring back a stored override an earlier change in the batch removed', async () => {
    const stored = { blacklist: ['a.example', 'b.example'] }
    ;(settingsConfig.loadUserSettings as Sinon.SinonStub).returns({
      ...baseSettings,
      limits: { event: { pubkey: stored } },
    })
    ;(settingsConfig.loadMergedSettings as Sinon.SinonStub).returns({
      ...baseSettings,
      limits: { event: { pubkey: stored } },
    })
    ;(settingsConfig.loadDefaults as Sinon.SinonStub).returns({
      ...baseSettings,
      limits: { event: { pubkey: { blacklist: [] } } },
    })
    request.body = {
      changes: [
        { path: 'limits.event.pubkey', value: {} },
        { path: 'limits.event.pubkey.blacklist[0]', value: 'c.example' },
      ],
    }

    const controller = new PatchAdminSettingsController(outboxRepository as any)
    await controller.handleRequest(request as any, response as any)

    expect(response.status).to.have.been.calledOnceWithExactly(200)
    const saved = (settingsConfig.saveSettings as Sinon.SinonStub).firstCall.args[0]
    expect(saved.limits.event.pubkey.blacklist).to.deep.equal(['c.example'])
  })

  it('reports an unappliable batch as a path issue instead of a 500', async () => {
    request.body = {
      changes: [
        { path: 'limits.event.pubkey.blacklist', value: [] },
        { path: 'limits.event.pubkey.blacklist[1]', value: 'b.example' },
      ],
    }

    const controller = new PatchAdminSettingsController(outboxRepository as any)
    await controller.handleRequest(request as any, response as any)

    expect(response.status).to.have.been.calledOnceWithExactly(400)
    expect(response.send.firstCall.args[0].issues[0].path).to.equal('limits.event.pubkey.blacklist[1]')
    expect(settingsConfig.saveSettings).not.to.have.been.called
  })
})
