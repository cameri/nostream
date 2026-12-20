import ora from 'ora'
import yaml from 'js-yaml'

import {
  getByPath,
  loadDefaults,
  loadMergedSettings,
  loadUserSettings,
  parseTypedValue,
  saveSettings,
  setByPath,
  toCategoryLabel,
  validatePathAgainstDefaults,
  validateSettings,
  withSettingsWriteLock,
} from '../../utils/settings-config'
import {
  isSecretEnvKey,
  isSupportedEnvKey,
  maskSecretValue,
  readEnvValues,
  upsertEnvValue,
  getUnsafeSecretReason,
  validateEnvPair,
  validateEnvValues,
} from '../utils/env-config'
import { detectRunningOverlays } from '../utils/docker'
import { logError, logInfo } from '../utils/output'
import { runStart, validateNginxBootstrap } from './start'
import { runStop } from './stop'

type ValueType = 'inferred' | 'json'

const toJson = (value: unknown): string => {
  return JSON.stringify(
    value,
    (_key, entry) => {
      if (typeof entry === 'bigint') {
        return entry.toString()
      }

      return entry
    },
    2,
  )
}

const serialize = (value: unknown): string => {
  if (typeof value === 'bigint') {
    return value.toString()
  }

  if (typeof value === 'string') {
    return value
  }

  if (value === undefined) {
    return 'undefined'
  }

  return yaml.dump(value, { lineWidth: 120 }).trimEnd()
}

const restartRelay = async (): Promise<number> => {
  const spinner = ora('Restarting relay...').start()

  const overlays = await detectRunningOverlays()
  if (!overlays) {
    spinner.fail('Restart failed: could not inspect running containers')
    return 1
  }

  if (overlays.nginx) {
    try {
      validateNginxBootstrap()
    } catch (error) {
      spinner.fail(`Restart failed before stopping relay: ${error instanceof Error ? error.message : String(error)}`)
      return 1
    }
  }

  const startOptions = {
    tor: overlays.tor,
    i2p: overlays.i2p,
    nginx: overlays.nginx,
    local: overlays.local,
  }
  const stopCode = await runStop(
    startOptions,
    [],
    { allowMissingNginxEnv: false, includeAll: false },
  )
  if (stopCode !== 0) {
    spinner.fail('Restart failed while stopping relay')
    return stopCode
  }

  const startCode = await runStart(startOptions, [])
  if (startCode !== 0) {
    spinner.fail('Restart failed while starting relay')
    return startCode
  }

  spinner.succeed('Relay restarted')
  return 0
}

export const runConfigList = async (options: { json?: boolean } = {}): Promise<number> => {
  const settings = loadMergedSettings()

  if (options.json) {
    logInfo(toJson(settings))
    return 0
  }

  logInfo(yaml.dump(settings, { lineWidth: 120 }))
  return 0
}

export const runConfigGet = async (path: string, options: { json?: boolean } = {}): Promise<number> => {
  const settings = loadMergedSettings() as unknown as Record<string, unknown>
  const value = getByPath(settings, path)

  if (value === undefined) {
    if (options.json) {
      process.stderr.write(`${JSON.stringify({ error: { message: `Path not found: ${path}`, code: 1 } })}\n`)
      return 1
    }

    logError(`Path not found: ${path}`)
    return 1
  }

  if (options.json) {
    logInfo(toJson(value))
    return 0
  }

  logInfo(serialize(value))
  return 0
}

export const runConfigSet = async (
  path: string,
  rawValue: string,
  options: {
    restart?: boolean
    validate?: boolean
    valueType?: ValueType
  } = {},
): Promise<number> => {
  const valueType = options.valueType ?? 'inferred'

  const pathIssues = validatePathAgainstDefaults(path)
  if (pathIssues.length > 0) {
    logError(pathIssues[0].message)
    return 1
  }

  // Read and write under the settings-file lock so a CLI update cannot clobber
  // a moderation ban written by a running relay in between.
  const outcome = await withSettingsWriteLock<
    | { ok: true }
    | { ok: false; validationIssues: Array<{ path: string; message: string }> }
  >(() => {
    const settings = loadUserSettings() as unknown as Record<string, unknown>
    const merged = loadMergedSettings() as unknown as Record<string, unknown>
    // With the defaults, writing one field of a default array keeps the rest of that array.
    const next = setByPath(settings, path, parseTypedValue(rawValue, valueType), loadDefaults() as any)

    if (options.validate !== false) {
      const mergedNext = setByPath(merged, path, getByPath(next, path))
      const validationIssues = validateSettings(mergedNext as any)

      if (validationIssues.length > 0) {
        return { ok: false as const, validationIssues }
      }
    }

    saveSettings(next as any)

    return { ok: true as const }
  })

  if ('validationIssues' in outcome) {
    logError('Config update rejected by validation:')
    for (const issue of outcome.validationIssues) {
      logError(`- ${issue.path}: ${issue.message}`)
    }

    return 1
  }

  logInfo(`Updated ${path}`)

  if (options.restart) {
    return restartRelay()
  }

  return 0
}

export const runConfigValidate = async (): Promise<number> => {
  const settings = loadMergedSettings()
  const issues = validateSettings(settings)

  if (issues.length === 0) {
    logInfo('Settings are valid')
    return 0
  }

  logError('Settings validation failed:')
  for (const issue of issues) {
    logError(`- ${issue.path}: ${issue.message}`)
  }

  return 1
}
export const runConfigEnvList = async (options: { showSecrets?: boolean } = {}): Promise<number> => {
  const values = readEnvValues()
  const entries = Object.entries(values).sort(([a], [b]) => a.localeCompare(b))

  if (entries.length === 0) {
    logInfo('No .env entries found')
    return 0
  }

  for (const [key, value] of entries) {
    const displayValue = options.showSecrets || !isSecretEnvKey(key) ? value : maskSecretValue(value)
    logInfo(`${key}=${displayValue}`)
  }

  return 0
}

export const runConfigEnvGet = async (key: string, options: { showSecrets?: boolean } = {}): Promise<number> => {
  const normalizedKey = key.trim()

  if (!isSupportedEnvKey(normalizedKey)) {
    logError(`Unsupported env key: ${normalizedKey}`)
    return 1
  }

  const values = readEnvValues()
  const value = values[normalizedKey]

  if (value === undefined) {
    logError(`Env key not set: ${normalizedKey}`)
    return 1
  }

  const displayValue = options.showSecrets || !isSecretEnvKey(normalizedKey) ? value : maskSecretValue(value)
  logInfo(displayValue)
  return 0
}

export const runConfigEnvSet = async (key: string, value: string): Promise<number> => {
  const normalizedKey = key.trim()

  if (!isSupportedEnvKey(normalizedKey)) {
    logError(`Unsupported env key: ${normalizedKey}`)
    return 1
  }

  const issue =
    validateEnvPair(normalizedKey, value) ?? (normalizedKey === 'SECRET' ? getUnsafeSecretReason(value) : undefined)
  if (issue) {
    logError(issue)
    return 1
  }

  upsertEnvValue(normalizedKey, value)
  logInfo(`Updated ${normalizedKey}`)
  return 0
}

export const runConfigEnvValidate = async (): Promise<number> => {
  const values = readEnvValues()
  const issues = validateEnvValues(values)

  if (issues.length === 0) {
    logInfo('Environment settings are valid')
    return 0
  }

  logError('Environment validation failed:')
  for (const issue of issues) {
    logError(`- ${toCategoryLabel(issue.path)} (${issue.path}): ${issue.message}`)
  }

  return 1
}
