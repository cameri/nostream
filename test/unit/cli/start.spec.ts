import { expect } from 'chai'
import fs from 'fs'
import os from 'os'
import path from 'path'

import { ensureNginxBootstrap } from '../../../src/cli/commands/start'

describe('ensureNginxBootstrap env resolution', () => {
  const originalCwd = process.cwd()
  const originalEnv = {
    RELAY_DOMAIN: process.env.RELAY_DOMAIN,
    CERTBOT_EMAIL: process.env.CERTBOT_EMAIL,
    HOST: process.env.HOST,
  }
  let tempDir: string

  beforeEach(() => {
    tempDir = fs.mkdtempSync(path.join(os.tmpdir(), 'nostream-nginx-env-'))
    fs.mkdirSync(path.join(tempDir, 'nginx', 'conf.d'), { recursive: true })
    fs.writeFileSync(
      path.join(tempDir, 'nginx', 'conf.d', 'nostream.conf.template'),
      'server_name ${RELAY_DOMAIN};\n',
    )

    for (const domain of ['relay.example.com', 'env.example.com']) {
      const sslDir = path.join(tempDir, 'nginx', 'ssl', 'live', domain)
      fs.mkdirSync(sslDir, { recursive: true })
      fs.writeFileSync(path.join(sslDir, 'fullchain.pem'), 'CERT')
      fs.writeFileSync(path.join(sslDir, 'privkey.pem'), 'KEY')
    }

    process.chdir(tempDir)
    delete process.env.RELAY_DOMAIN
    delete process.env.CERTBOT_EMAIL
    delete process.env.HOST
  })

  afterEach(() => {
    process.chdir(originalCwd)
    for (const [key, value] of Object.entries(originalEnv)) {
      if (value === undefined) {
        delete process.env[key]
      } else {
        process.env[key] = value
      }
    }
    fs.rmSync(tempDir, { recursive: true, force: true })
  })

  const render = () => fs.readFileSync(path.join(tempDir, 'nginx', 'conf.d', 'nostream.conf'), 'utf-8')

  it('reads nginx variables from .env when the shell leaves them unset', async () => {
    fs.writeFileSync(
      path.join(tempDir, '.env'),
      'RELAY_DOMAIN=relay.example.com\nCERTBOT_EMAIL=ops@example.com\n',
    )

    await ensureNginxBootstrap()

    expect(render()).to.equal('server_name relay.example.com;\n')
  })

  it('prefers exported values over .env', async () => {
    fs.writeFileSync(
      path.join(tempDir, '.env'),
      'RELAY_DOMAIN=relay.example.com\nCERTBOT_EMAIL=ops@example.com\n',
    )
    process.env.RELAY_DOMAIN = 'env.example.com'
    process.env.CERTBOT_EMAIL = 'env@example.com'

    await ensureNginxBootstrap()

    expect(render()).to.equal('server_name env.example.com;\n')
  })

  it('expands Compose-style references in .env', async () => {
    fs.writeFileSync(
      path.join(tempDir, '.env'),
      'HOST=relay.example.com\nRELAY_DOMAIN=${HOST}\nCERTBOT_EMAIL=ops@example.com\n',
    )

    await ensureNginxBootstrap()

    expect(render()).to.equal('server_name relay.example.com;\n')
  })

  it('uses exported variables when expanding .env references', async () => {
    fs.writeFileSync(
      path.join(tempDir, '.env'),
      'HOST=relay.example.com\nRELAY_DOMAIN=${HOST}\nCERTBOT_EMAIL=ops@example.com\n',
    )
    process.env.HOST = 'env.example.com'

    await ensureNginxBootstrap()

    expect(render()).to.equal('server_name env.example.com;\n')
  })

  it('keeps single-quoted .env values literal', async () => {
    fs.writeFileSync(
      path.join(tempDir, '.env'),
      "HOST=relay.example.com\nRELAY_DOMAIN='${HOST}'\nCERTBOT_EMAIL=ops@example.com\n",
    )

    try {
      await ensureNginxBootstrap()
      expect.fail('expected a validation error')
    } catch (error) {
      expect((error as Error).message).to.include('valid fully-qualified domain name')
    }
  })
})
