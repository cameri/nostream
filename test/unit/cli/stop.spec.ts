import { expect } from 'chai'
import fs from 'fs'
import os from 'os'
import path from 'path'
import sinon from 'sinon'

import { runConfigSet } from '../../../src/cli/commands/config'
import { runStop } from '../../../src/cli/commands/stop'
import * as startCommand from '../../../src/cli/commands/start'
import * as stopCommand from '../../../src/cli/commands/stop'
import * as dockerUtils from '../../../src/cli/utils/docker'

describe('runStop nginx variables', () => {
  const originalEnv = { RELAY_DOMAIN: process.env.RELAY_DOMAIN, CERTBOT_EMAIL: process.env.CERTBOT_EMAIL }

  beforeEach(() => {
    delete process.env.RELAY_DOMAIN
    delete process.env.CERTBOT_EMAIL
  })

  afterEach(() => {
    sinon.restore()
    for (const [key, value] of Object.entries(originalEnv)) {
      if (value === undefined) {
        delete process.env[key]
      } else {
        process.env[key] = value
      }
    }
  })

  it('supplies placeholders for a direct stop', async () => {
    const runDockerComposeStub = sinon.stub(dockerUtils, 'runDockerCompose').resolves(0)

    expect(await runStop({ nginx: true }, [])).to.equal(0)
    expect(runDockerComposeStub.firstCall.args[0].files).to.include('docker-compose.nginx.yml')
    expect(runDockerComposeStub.firstCall.args[0].env).to.deep.equal({
      RELAY_DOMAIN: 'unused.invalid',
      CERTBOT_EMAIL: 'unused@unused.invalid',
    })
  })

  it('leaves placeholders out when a caller must fail fast', async () => {
    const runDockerComposeStub = sinon.stub(dockerUtils, 'runDockerCompose').resolves(1)

    expect(await runStop({ all: true }, [], false)).to.equal(1)
    expect(runDockerComposeStub.firstCall.args[0].files).to.include('docker-compose.nginx.yml')
    expect(runDockerComposeStub.firstCall.args[0].env).to.deep.equal({})
  })
})

describe('config set --restart', () => {
  const originalConfigDir = process.env.NOSTR_CONFIG_DIR
  let tempDir: string

  beforeEach(() => {
    tempDir = fs.mkdtempSync(path.join(os.tmpdir(), 'nostream-config-restart-'))
    process.env.NOSTR_CONFIG_DIR = tempDir
  })

  afterEach(() => {
    sinon.restore()
    if (originalConfigDir === undefined) {
      delete process.env.NOSTR_CONFIG_DIR
    } else {
      process.env.NOSTR_CONFIG_DIR = originalConfigDir
    }
    fs.rmSync(tempDir, { recursive: true, force: true })
  })

  it('keeps the fail-fast stop for restart', async () => {
    const runStopStub = sinon.stub(stopCommand, 'runStop').resolves(0)
    const runStartStub = sinon.stub(startCommand, 'runStart').resolves(0)

    expect(
      await runConfigSet('limits.event.retention.maxDays', '30', { restart: true, validate: false }),
    ).to.equal(0)
    expect(runStopStub.firstCall.args).to.deep.equal([{ all: true }, [], false])
    expect(runStartStub.calledOnce).to.equal(true)
  })
})
