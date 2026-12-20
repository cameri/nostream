import fs from 'fs'
import os from 'os'
import { basename, dirname, join, resolve } from 'path'
import yaml from 'js-yaml'

import { resolveEnvSetting } from './env-config'
import { getConfigBaseDir, getProjectPath } from './paths'
import { runCommand, runCommandWithOutput } from './process'

export type ComposeOptions = {
  files: string[]
  args: string[]
  env?: NodeJS.ProcessEnv
}

export const resolveComposeFile = (filename: string): string => getProjectPath(filename)

export const buildComposeArgs = (files: string[], args: string[]): string[] => {
  const out: string[] = []

  for (const file of files) {
    const fullPath = resolveComposeFile(file)
    if (fs.existsSync(fullPath)) {
      out.push('-f', fullPath)
    }
  }

  return [...out, ...args]
}

// The directory the CLI prepares settings in (NOSTR_CONFIG_DIR, or .nostr in the project) on the host. The compose file
// mounts it into the relay under another name, because NOSTR_CONFIG_DIR is the path inside the container there, so a
// relay started from a different configuration directory does not read the defaults from the project's .nostr instead.
export const composeConfigEnv = (): NodeJS.ProcessEnv => ({ NOSTR_CONFIG_HOST_DIR: resolve(getConfigBaseDir()) })

export const runDockerCompose = async ({ files, args, env }: ComposeOptions): Promise<number> => {
  const composeArgs = buildComposeArgs(files, args)
  return runCommand('docker', ['compose', ...composeArgs], { env: { ...composeConfigEnv(), ...env } })
}

export type RunningOverlays = {
  tor: boolean
  i2p: boolean
  nginx: boolean
  local: boolean
}

export const getComposeProjectName = (): string => {
  const configured = resolveEnvSetting('COMPOSE_PROJECT_NAME')?.trim()
  if (configured) {
    return configured
  }

  const composeFile = resolveComposeFile('docker-compose.yml')
  try {
    const config = yaml.load(fs.readFileSync(composeFile, 'utf-8')) as { name?: unknown } | undefined
    if (typeof config?.name === 'string' && config.name.trim()) {
      return config.name.trim()
    }
  } catch {
    // Fall back to Compose's default project name.
  }

  return basename(dirname(composeFile)).toLowerCase()
}

export const detectRunningOverlays = async (): Promise<RunningOverlays | undefined> => {
  const composeFile = resolveComposeFile('docker-compose.yml')
  const projectName = getComposeProjectName()
  const result = await runCommandWithOutput('docker', [
    'ps',
    '--format',
    '{{.Names}}\t{{.Label "com.docker.compose.project"}}\t{{.Label "com.docker.compose.project.config_files"}}',
  ])
  if (!result.ok || result.code !== 0) {
    return undefined
  }

  const names = new Set<string>()
  for (const line of result.stdout.split(/\r?\n/)) {
    const [name, project = '', configFiles = ''] = line.split('\t')
    if (!name || project !== projectName) {
      continue
    }

    const files = configFiles
      .split(',')
      .map((file) => file.trim())
      .filter(Boolean)
    if (files.some((file) => resolve(file) === composeFile)) {
      names.add(name.trim())
    }
  }

  return {
    tor: names.has('tor'),
    i2p: names.has('i2pd'),
    nginx: names.has('nostream-nginx'),
    local: names.has('caddy'),
  }
}

export const createPortOverrideComposeFile = (port: number): string => {
  const tempFile = join(os.tmpdir(), `nostream-port-override-${process.pid}-${Date.now()}.yml`)
  const content = [
    'services:',
    '  nostream:',
    '    environment:',
    `      RELAY_PORT: ${port}`,
    '    ports:',
    `      - 127.0.0.1:${port}:${port}`,
  ].join('\n')

  fs.writeFileSync(tempFile, content, { encoding: 'utf-8' })
  return tempFile
}
