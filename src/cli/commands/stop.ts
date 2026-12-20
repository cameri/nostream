import ora from 'ora'

import { StopOptions } from '../types'
import { runDockerCompose } from '../utils/docker'
import { resolveEnvSetting } from '../utils/env-config'

type StopComposeOptions = {
  allowMissingNginxEnv?: boolean
  includeAll?: boolean
}

export const runStop = async (
  options: StopOptions,
  passthrough: string[],
  { allowMissingNginxEnv = true, includeAll: includeAllOverride }: StopComposeOptions = {},
): Promise<number> => {
  const composeFiles = ['docker-compose.yml']

  const includeAll =
    includeAllOverride ?? (options.all || (!options.tor && !options.i2p && !options.nginx && !options.local))

  if (includeAll || options.tor) {
    composeFiles.push('docker-compose.tor.yml')
  }

  if (includeAll || options.i2p) {
    composeFiles.push('docker-compose.i2p.yml')
  }

  // The nginx overlay requires RELAY_DOMAIN and CERTBOT_EMAIL (`${VAR:?}`), and compose checks them before running even
  // `down`, which never uses them. A direct stop may stand in a placeholder for each one that is unset, but restart
  // and update start again without the nginx overlay, so they must keep failing fast instead of tearing nginx down.
  const env: NodeJS.ProcessEnv = {}

  if (includeAll || options.nginx) {
    composeFiles.push('docker-compose.nginx.yml')
    if (allowMissingNginxEnv) {
      env.RELAY_DOMAIN = resolveEnvSetting('RELAY_DOMAIN') || 'unused.invalid'
      env.CERTBOT_EMAIL = resolveEnvSetting('CERTBOT_EMAIL') || 'unused@unused.invalid'
    }
  }

  if (includeAll || options.local) {
    composeFiles.push('docker-compose.local.yml')
  }

  const spinner = ora('Stopping relay...').start()
  const code = await runDockerCompose({
    files: composeFiles,
    args: ['down', ...passthrough],
    env,
  })

  if (code === 0) {
    spinner.succeed('Relay stop command completed')
  } else {
    spinner.fail('Relay stop command failed')
  }

  return code
}
