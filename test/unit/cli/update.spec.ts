import { execFileSync } from 'node:child_process'
import fs from 'node:fs'
import os from 'node:os'
import path from 'node:path'

import { expect } from 'chai'
import sinon from 'sinon'

import { runUpdate, STASH_ARGS, STASH_ENV } from '../../../src/cli/commands/update'
import * as dockerUtils from '../../../src/cli/utils/docker'
import * as processUtils from '../../../src/cli/utils/process'
import * as startCommand from '../../../src/cli/commands/start'
import * as stopCommand from '../../../src/cli/commands/stop'

describe('runUpdate', () => {
  let detectOverlays: sinon.SinonStub

  beforeEach(() => {
    detectOverlays = sinon.stub(dockerUtils, 'detectRunningOverlays').resolves({
      tor: false,
      i2p: false,
      nginx: false,
      local: false,
    })
  })

  afterEach(() => {
    sinon.restore()
  })

  it('attempts to restore stash when pull fails and stash was created', async () => {
    const runStopStub = sinon.stub(stopCommand, 'runStop').resolves(0)
    const runStartStub = sinon.stub(startCommand, 'runStart').resolves(0)
    sinon.stub(processUtils, 'runCommandWithOutput').resolves({
      ok: true,
      code: 0,
      stdout: 'Saved working directory and index state WIP on main: abc123',
      stderr: '',
    })
    const runCommandStub = sinon.stub(processUtils, 'runCommand').onFirstCall().resolves(1).onSecondCall().resolves(0)

    const code = await runUpdate([])

    expect(code).to.equal(1)
    expect(runStopStub.firstCall.args).to.deep.equal([
      { tor: false, i2p: false, nginx: false, local: false },
      [],
      { allowMissingNginxEnv: false, includeAll: false },
    ])
    expect(runCommandStub.firstCall.args).to.deep.equal(['git', ['pull']])
    expect(runCommandStub.secondCall.args).to.deep.equal(['git', ['stash', 'pop']])
    expect(runStartStub.called).to.equal(false)
  })

  it('returns restore failure code when pull and stash restore both fail', async () => {
    sinon.stub(stopCommand, 'runStop').resolves(0)
    const runStartStub = sinon.stub(startCommand, 'runStart').resolves(0)
    sinon.stub(processUtils, 'runCommandWithOutput').resolves({
      ok: true,
      code: 0,
      stdout: 'Saved working directory and index state WIP on main: abc123',
      stderr: '',
    })
    const runCommandStub = sinon.stub(processUtils, 'runCommand').onFirstCall().resolves(1).onSecondCall().resolves(2)

    const code = await runUpdate([])

    expect(code).to.equal(2)
    expect(runCommandStub.firstCall.args).to.deep.equal(['git', ['pull']])
    expect(runCommandStub.secondCall.args).to.deep.equal(['git', ['stash', 'pop']])
    expect(runStartStub.called).to.equal(false)
  })

  it('restarts the overlays that were running before the stop', async () => {
    detectOverlays.resolves({ tor: true, i2p: false, nginx: true, local: false })
    sinon.stub(startCommand, 'validateNginxBootstrap').returns({
      relayDomain: 'relay.example.com',
      templateContent: '',
    })
    const runStopStub = sinon.stub(stopCommand, 'runStop').resolves(0)
    const runStartStub = sinon.stub(startCommand, 'runStart').resolves(0)
    sinon.stub(processUtils, 'runCommandWithOutput').resolves({
      ok: true,
      code: 0,
      stdout: 'No local changes to save',
      stderr: '',
    })
    sinon.stub(processUtils, 'runCommand').resolves(0)

    expect(await runUpdate([])).to.equal(0)

    expect(runStopStub.firstCall.args).to.deep.equal([
      { tor: true, i2p: false, nginx: true, local: false },
      [],
      { allowMissingNginxEnv: false, includeAll: false },
    ])
    expect(runStartStub.firstCall.args).to.deep.equal([
      { tor: true, i2p: false, nginx: true, local: false },
      [],
    ])
  })

  it('stashes with the arguments that leave nginx/ssl out, in the C locale', async () => {
    sinon.stub(stopCommand, 'runStop').resolves(0)
    sinon.stub(startCommand, 'runStart').resolves(0)
    const runCommandWithOutputStub = sinon.stub(processUtils, 'runCommandWithOutput').resolves({
      ok: true,
      code: 0,
      stdout: 'No local changes to save',
      stderr: '',
    })
    sinon.stub(processUtils, 'runCommand').resolves(0)

    await runUpdate([])

    expect(runCommandWithOutputStub.firstCall.args).to.deep.equal(['git', STASH_ARGS, { env: STASH_ENV }])
    expect(STASH_ENV).to.deep.equal({ LC_ALL: 'C' })
  })

  describe('the stash', () => {
    let repo: string
    // The fixture is its own repository: variables that point git at the caller's checkout are dropped, and neither the
    // developer's global or system configuration (commit signing, hooks, templates) nor their locale applies to it.
    const isolatedEnv = (): NodeJS.ProcessEnv => {
      const env = Object.fromEntries(Object.entries(process.env).filter(([name]) => !name.startsWith('GIT_')))
      return { ...env, GIT_CONFIG_GLOBAL: os.devNull, GIT_CONFIG_NOSYSTEM: '1', LC_ALL: 'C' }
    }
    const git = (...args: string[]) =>
      execFileSync('git', ['-c', 'commit.gpgsign=false', '-c', `core.hooksPath=${os.devNull}`, ...args], {
        cwd: repo,
        encoding: 'utf-8',
        env: isolatedEnv(),
      })
    const stashPaths = () =>
      git('stash', 'show', '--include-untracked', '--name-only', 'stash@{0}').split('\n').filter(Boolean)

    beforeEach(() => {
      repo = fs.mkdtempSync(path.join(os.tmpdir(), 'nostream-update-'))
      git('init', '-q')
      git('config', 'user.email', 'test@example.com')
      git('config', 'user.name', 'test')
      fs.writeFileSync(path.join(repo, 'tracked'), 'tracked')
      git('add', 'tracked')
      git('commit', '-q', '-m', 'initial')
      fs.mkdirSync(path.join(repo, 'nginx/ssl/live/relay.example'), { recursive: true })
      fs.writeFileSync(path.join(repo, 'nginx/ssl/live/relay.example/privkey.pem'), 'PRIVATE KEY', { mode: 0o600 })
    })

    afterEach(() => {
      fs.rmSync(repo, { recursive: true, force: true })
    })

    // An older checkout has no ignore rule for nginx/ssl until the pull that follows the stash.
    it('keeps a private key under nginx/ssl out of the stash and in place', () => {
      fs.writeFileSync(path.join(repo, 'notes.txt'), 'local')

      git(...STASH_ARGS)

      expect(stashPaths()).to.deep.equal(['notes.txt'])
      const key = path.join(repo, 'nginx/ssl/live/relay.example/privkey.pem')
      expect(fs.readFileSync(key, 'utf-8')).to.equal('PRIVATE KEY')
      expect(fs.statSync(key).mode & 0o777).to.equal(0o600)
    })

    it('still stashes the other local files and restores them', () => {
      fs.writeFileSync(path.join(repo, 'notes.txt'), 'local')
      fs.writeFileSync(path.join(repo, 'tracked'), 'changed')

      git(...STASH_ARGS)
      expect(fs.existsSync(path.join(repo, 'notes.txt'))).to.equal(false)
      git('stash', 'pop', '-q')

      expect(fs.readFileSync(path.join(repo, 'notes.txt'), 'utf-8')).to.equal('local')
      expect(fs.readFileSync(path.join(repo, 'tracked'), 'utf-8')).to.equal('changed')
    })

    it('leaves nothing to stash when nginx/ssl is the only local change', () => {
      expect(git(...STASH_ARGS)).to.contain('No local changes to save')
    })

    it('does not depend on the directory it runs in', () => {
      fs.mkdirSync(path.join(repo, 'sub'))
      fs.writeFileSync(path.join(repo, 'notes.txt'), 'local')

      execFileSync('git', [...STASH_ARGS], { cwd: path.join(repo, 'sub'), env: isolatedEnv() })

      expect(stashPaths()).to.deep.equal(['notes.txt'])
    })

    it('is kept out of a plain stash by the project .gitignore', () => {
      fs.copyFileSync(path.resolve(__dirname, '../../../.gitignore'), path.join(repo, '.gitignore'))
      git('add', '.gitignore')
      git('commit', '-q', '-m', 'ignore')

      expect(git('stash', 'push', '-u', '-m', 'plain')).to.contain('No local changes to save')
    })
  })
})
