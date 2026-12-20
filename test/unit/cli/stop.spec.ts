import { expect } from 'chai'
import fs from 'fs'
import os from 'os'
import path from 'path'
import sinon from 'sinon'

import { runConfigSet } from '../../../src/cli/commands/config'
import { runDevDockerClean } from '../../../src/cli/commands/dev'
import { runStop } from '../../../src/cli/commands/stop'
import * as startCommand from '../../../src/cli/commands/start'
import * as stopCommand from '../../../src/cli/commands/stop'
import * as dockerUtils from '../../../src/cli/utils/docker'
import * as envConfig from '../../../src/cli/utils/env-config'
import * as processUtils from '../../../src/cli/utils/process'

describe('runStop nginx variables', () => {
  const originalEnv = { RELAY_DOMAIN: process.env.RELAY_DOMAIN, CERTBOT_EMAIL: process.env.CERTBOT_EMAIL }

  beforeEach(() => {
    sinon.stub(envConfig, 'resolveEnvSetting').returns(undefined)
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

    expect(
      await runStop({ nginx: true }, [], { allowMissingNginxEnv: false, includeAll: false }),
    ).to.equal(1)
    expect(runDockerComposeStub.firstCall.args[0].files).to.include('docker-compose.nginx.yml')
    expect(runDockerComposeStub.firstCall.args[0].env).to.deep.equal({})
  })

  it('does not include the nginx overlay for a base-only restart stop', async () => {
    const runDockerComposeStub = sinon.stub(dockerUtils, 'runDockerCompose').resolves(0)

    expect(
      await runStop({}, [], { allowMissingNginxEnv: false, includeAll: false }),
    ).to.equal(0)
    expect(runDockerComposeStub.firstCall.args[0].files).to.deep.equal(['docker-compose.yml'])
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

  it('restores the nginx overlay after preflighting it', async () => {
    sinon.stub(dockerUtils, 'detectRunningOverlays').resolves({
      tor: false,
      i2p: false,
      nginx: true,
      local: false,
    })
    const validateNginxStub = sinon
      .stub(startCommand, 'validateNginxBootstrap')
      .returns({ relayDomain: 'relay.example.com', templateContent: '' })
    const runStopStub = sinon.stub(stopCommand, 'runStop').resolves(0)
    const runStartStub = sinon.stub(startCommand, 'runStart').resolves(0)

    expect(
      await runConfigSet('limits.event.retention.maxDays', '30', { restart: true, validate: false }),
    ).to.equal(0)
    expect(validateNginxStub.calledOnce).to.equal(true)
    expect(runStopStub.firstCall.args).to.deep.equal([
      { tor: false, i2p: false, nginx: true, local: false },
      [],
      { allowMissingNginxEnv: false, includeAll: false },
    ])
    expect(runStartStub.firstCall.args).to.deep.equal([
      { tor: false, i2p: false, nginx: true, local: false },
      [],
    ])
  })

  it('restarts a base-only stack without nginx variables', async () => {
    sinon.stub(dockerUtils, 'detectRunningOverlays').resolves({
      tor: false,
      i2p: false,
      nginx: false,
      local: false,
    })
    const validateNginxStub = sinon.stub(startCommand, 'validateNginxBootstrap')
    const runStopStub = sinon.stub(stopCommand, 'runStop').resolves(0)
    const runStartStub = sinon.stub(startCommand, 'runStart').resolves(0)

    expect(
      await runConfigSet('limits.event.retention.maxDays', '30', { restart: true, validate: false }),
    ).to.equal(0)
    expect(validateNginxStub.called).to.equal(false)
    expect(runStopStub.firstCall.args).to.deep.equal([
      { tor: false, i2p: false, nginx: false, local: false },
      [],
      { allowMissingNginxEnv: false, includeAll: false },
    ])
    expect(runStartStub.firstCall.args).to.deep.equal([
      { tor: false, i2p: false, nginx: false, local: false },
      [],
    ])
  })

  it('leaves the relay up when nginx preflight fails', async () => {
    sinon.stub(dockerUtils, 'detectRunningOverlays').resolves({
      tor: false,
      i2p: false,
      nginx: true,
      local: false,
    })
    sinon.stub(startCommand, 'validateNginxBootstrap').throws(new Error('RELAY_DOMAIN is required'))
    const runStopStub = sinon.stub(stopCommand, 'runStop').resolves(0)
    const runStartStub = sinon.stub(startCommand, 'runStart').resolves(0)

    expect(
      await runConfigSet('limits.event.retention.maxDays', '30', { restart: true, validate: false }),
    ).to.equal(1)
    expect(runStopStub.called).to.equal(false)
    expect(runStartStub.called).to.equal(false)
  })
})

describe('dev docker clean', () => {
  const originalEnv = { RELAY_DOMAIN: process.env.RELAY_DOMAIN, CERTBOT_EMAIL: process.env.CERTBOT_EMAIL }

  beforeEach(() => {
    sinon.stub(envConfig, 'resolveEnvSetting').returns(undefined)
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

  it('skips the inactive nginx overlay and prunes a base-only stack without nginx settings', async () => {
    sinon.stub(dockerUtils, 'detectRunningOverlays').resolves({
      tor: false,
      i2p: false,
      nginx: false,
      local: false,
    })
    const runDockerComposeStub = sinon.stub(dockerUtils, 'runDockerCompose').resolves(0)
    const runCommandStub = sinon.stub(processUtils, 'runCommand').resolves(0)

    expect(await runDevDockerClean({ yes: true })).to.equal(0)

    expect(runDockerComposeStub.firstCall.args[0].files).to.deep.equal(['docker-compose.yml'])
    expect(runDockerComposeStub.firstCall.args[0].env).to.deep.equal({})
    expect(runCommandStub.firstCall.args).to.deep.equal(['docker', ['system', 'prune', '-a', '-f']])
    expect(runCommandStub.secondCall.args).to.deep.equal(['docker', ['volume', 'prune', '-f']])
  })

  it('does not prune when the running nginx overlay lacks settings', async () => {
    sinon.stub(dockerUtils, 'detectRunningOverlays').resolves({
      tor: false,
      i2p: false,
      nginx: true,
      local: false,
    })
    const runDockerComposeStub = sinon.stub(dockerUtils, 'runDockerCompose').resolves(1)
    const runCommandStub = sinon.stub(processUtils, 'runCommand').resolves(0)

    expect(await runDevDockerClean({ yes: true })).to.equal(1)

    expect(runDockerComposeStub.firstCall.args[0].files).to.include('docker-compose.nginx.yml')
    expect(runDockerComposeStub.firstCall.args[0].env).to.deep.equal({})
    expect(runCommandStub.called).to.equal(false)
  })

  it('includes the local overlay in cleanup when Caddy is running', async () => {
    sinon.stub(dockerUtils, 'detectRunningOverlays').resolves({
      tor: false,
      i2p: false,
      nginx: false,
      local: true,
    })
    const runDockerComposeStub = sinon.stub(dockerUtils, 'runDockerCompose').resolves(0)
    sinon.stub(processUtils, 'runCommand').resolves(0)

    expect(await runDevDockerClean({ yes: true })).to.equal(0)
    expect(runDockerComposeStub.firstCall.args[0].files).to.include('docker-compose.local.yml')
  })
})
