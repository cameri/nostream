import { expect } from 'chai'
import fs from 'fs'
import yaml from 'js-yaml'
import os from 'os'
import path from 'path'
import sinon from 'sinon'

import * as processUtils from '../../../src/cli/utils/process'
import {
  buildComposeArgs,
  composeConfigEnv,
  createPortOverrideComposeFile,
  detectRunningOverlays,
  getComposeProjectName,
  runDockerCompose,
} from '../../../src/cli/utils/docker'

describe('cli docker utils', () => {
  afterEach(() => {
    sinon.restore()
  })

  it('detects running overlay containers from this Compose project only', async () => {
    const baseFile = path.resolve('docker-compose.yml')
    const nginxFile = path.resolve('docker-compose.nginx.yml')
    const project = getComposeProjectName()
    const runCommandWithOutputStub = sinon.stub(processUtils, 'runCommandWithOutput').resolves({
      ok: true,
      code: 0,
      stdout: [
        `nostream\t${project}\t${baseFile}`,
        `nostream-nginx\t${project}\t${baseFile},${nginxFile}`,
        `i2pd\t${project}\t${baseFile}`,
        `caddy\t${project}\t${baseFile}`,
        `tor\tother-project\t${baseFile}`,
      ].join('\n'),
      stderr: '',
    })

    expect(await detectRunningOverlays()).to.deep.equal({
      tor: false,
      i2p: true,
      nginx: true,
      local: true,
    })
    expect(runCommandWithOutputStub.firstCall.args).to.deep.equal([
      'docker',
      [
        'ps',
        '--format',
        '{{.Names}}\t{{.Label "com.docker.compose.project"}}\t{{.Label "com.docker.compose.project.config_files"}}',
      ],
    ])
  })

  it('reports an unavailable container listing', async () => {
    sinon.stub(processUtils, 'runCommandWithOutput').resolves({
      ok: false,
      reason: 'not-found',
      stdout: '',
      stderr: '',
    })

    expect(await detectRunningOverlays()).to.equal(undefined)
  })

  it('includes only existing compose files', () => {
    const existsSyncStub = sinon
      .stub(fs, 'existsSync')
      .callsFake((input) => String(input).includes('docker-compose.yml'))

    const args = buildComposeArgs(['docker-compose.yml', 'docker-compose.tor.yml'], ['up'])

    expect(existsSyncStub.called).to.equal(true)
    expect(args).to.include('up')
    expect(args).to.include(path.join(process.cwd(), 'docker-compose.yml'))
    expect(args).to.not.include(path.join(process.cwd(), 'docker-compose.tor.yml'))
  })

  it('creates a temporary port override compose file', () => {
    const tempFile = createPortOverrideComposeFile(9999)
    const content = fs.readFileSync(tempFile, 'utf-8')

    expect(tempFile.startsWith(os.tmpdir())).to.equal(true)
    expect(content).to.include('127.0.0.1:9999:9999')

    fs.unlinkSync(tempFile)
  })

  describe('the configuration directory the relay is started with', () => {
    let previousConfigDir: string | undefined

    beforeEach(() => {
      previousConfigDir = process.env.NOSTR_CONFIG_DIR
    })

    afterEach(() => {
      if (previousConfigDir === undefined) {
        delete process.env.NOSTR_CONFIG_DIR
      } else {
        process.env.NOSTR_CONFIG_DIR = previousConfigDir
      }
    })

    it('is the one NOSTR_CONFIG_DIR names', () => {
      process.env.NOSTR_CONFIG_DIR = '/srv/relay-conf'

      expect(composeConfigEnv()).to.deep.equal({ NOSTR_CONFIG_HOST_DIR: '/srv/relay-conf' })
    })

    it('is an absolute path, since the compose file mounts it', () => {
      process.env.NOSTR_CONFIG_DIR = 'conf/relay'

      expect(composeConfigEnv()).to.deep.equal({ NOSTR_CONFIG_HOST_DIR: path.resolve('conf/relay') })
    })

    it('is .nostr in the project when NOSTR_CONFIG_DIR is not set', () => {
      delete process.env.NOSTR_CONFIG_DIR

      expect(composeConfigEnv()).to.deep.equal({ NOSTR_CONFIG_HOST_DIR: path.join(process.cwd(), '.nostr') })
    })

    it('reaches docker compose next to the variables the command adds', async () => {
      process.env.NOSTR_CONFIG_DIR = '/srv/relay-conf'
      const runCommandStub = sinon.stub(processUtils, 'runCommand').resolves(0)

      await runDockerCompose({ files: [], args: ['up'], env: { DEBUG: 'primary:*' } })

      expect(runCommandStub.firstCall.args[0]).to.equal('docker')
      expect(runCommandStub.firstCall.args[2]).to.deep.equal({
        env: { NOSTR_CONFIG_HOST_DIR: '/srv/relay-conf', DEBUG: 'primary:*' },
      })
    })
  })

  it('mounts the configuration directory the CLI prepared into the relay, and .nostr when there is none', () => {
    const compose = yaml.load(fs.readFileSync(path.join(process.cwd(), 'docker-compose.yml'), 'utf-8')) as {
      services: { nostream: { volumes: string[] } }
    }

    const mounts = compose.services.nostream.volumes.filter((volume) => volume.endsWith(':/home/node/.nostr'))

    expect(mounts).to.deep.equal(['${NOSTR_CONFIG_HOST_DIR:-${PWD}/.nostr}:/home/node/.nostr'])
  })
})
