import { Request, Response } from 'express'

import { Settings } from '../../@types/settings'
import { IController } from '../../@types/controllers'
import { adminSettingsPatchBodySchema } from '../../schemas/admin-settings-schema'
import {
  appendSettingsAuditLog,
  getByPath,
  loadDefaults,
  loadMergedSettings,
  loadUserSettings,
  saveSettings,
  SettingsPathError,
  setByPath,
  validatePathAgainstDefaults,
  validateSettings,
  withSettingsWriteLock,
} from '../../utils/settings-config'
import {
  changedWriteProtectedSettingsPaths,
  isWriteProtectedSettingsPath,
  redactSettingsValue,
} from '../../utils/settings-redaction'
import { validateSchema } from '../../utils/validation'
import { INotificationOutboxRepository } from '../../@types/repositories'
import { OperatorNotificationEventType } from '../../@types/operator-notifications'
import { redactSettingsSecrets } from '../../utils/settings-redaction'
import { createLogger } from '../../factories/logger-factory'
import { recordAdminAuditFromRequest } from '../../utils/record-admin-audit'

const logger = createLogger('patch-admin-settings-controller')

export class PatchAdminSettingsController implements IController {
  public constructor(private readonly notificationOutboxRepository: INotificationOutboxRepository) {}

  public async handleRequest(request: Request, response: Response): Promise<void> {
    const validation = validateSchema(adminSettingsPatchBodySchema)(request.body)
    if (validation.error) {
      response.status(400).setHeader('content-type', 'application/json').send({ error: 'Invalid request' })
      return
    }

    const changes = 'changes' in validation.value ? validation.value.changes : [validation.value]
    const issues = changes.flatMap(({ path }) => {
      if (isWriteProtectedSettingsPath(path)) {
        return [{ path, message: 'Path is write-protected' }]
      }

      return validatePathAgainstDefaults(path)
    })

    if (issues.length > 0) {
      response.status(400).setHeader('content-type', 'application/json').send({ error: 'Validation failed', issues })
      return
    }

    // Every writer of settings.yaml takes this lock. Reading inside it is what
    // stops an ordinary settings save from writing a document read before a
    // moderation ban was applied, which would silently undo the ban.
    const outcome = await withSettingsWriteLock<
      | { ok: true; nextUserSettings: Record<string, unknown> }
      | { ok: false; issues: Array<{ path: string; message: string }> }
    >(() => {
      const userSettings = loadUserSettings() as unknown as Record<string, unknown>
      const merged = loadMergedSettings() as unknown as Record<string, unknown>
      // The seed for an indexed write. Only a key the working settings lack is seeded, so the effective
      // array there is the default one: reading it from `merged` (the pre-batch settings) would bring back
      // an override an earlier change in the same batch removed.
      const defaults = loadDefaults() as unknown as Record<string, unknown>
      // Taken before the changes are applied, in case applying them edits this object in place.
      const protectedBefore = JSON.parse(JSON.stringify(userSettings)) as Record<string, unknown>
      let nextUserSettings: Record<string, unknown>
      // Each change's value in the state right after it was applied, not its value at the end of the batch.
      // A later change can replace an array an earlier one wrote into, so reading every path from the final
      // settings would replay change 3 before change 2 and fail on a batch whose final settings are valid.
      const applied: unknown[] = []
      try {
        // With the defaults, writing one field of a default array keeps the rest of that array.
        nextUserSettings = changes.reduce((settings, change) => {
          const next = setByPath(settings, change.path, change.value, defaults)
          applied.push(getByPath(next, change.path))
          return next
        }, userSettings)
      } catch (error) {
        // An index past the end of an array can only be found once the settings are read.
        if (error instanceof SettingsPathError) {
          return { ok: false as const, issues: [{ path: error.path, message: error.message }] }
        }
        throw error
      }

      // The paths of the request were checked above, but a change to a path that holds a protected value, such as
      // replacing `admin`, writes that value too. Compare what would be saved with what is stored.
      const changedProtected = changedWriteProtectedSettingsPaths(protectedBefore, nextUserSettings)
      if (changedProtected.length > 0) {
        return {
          ok: false as const,
          issues: changedProtected.map((path) => ({ path, message: 'Path is write-protected' })),
        }
      }

      // The replay runs the same writes in the same order onto the merged settings, with the same seed the
      // first pass used, so it can only fail where the first pass already did.
      let mergedNext: Record<string, unknown>
      try {
        // The seed is the same `defaults`, as in the first pass: a replay of `limits.event = {}` copies
        // the default array again rather than starting it empty.
        mergedNext = changes.reduce(
          (settings, change, index) => setByPath(settings, change.path, applied[index], defaults),
          merged,
        )
      } catch (error) {
        if (error instanceof SettingsPathError) {
          return { ok: false as const, issues: [{ path: error.path, message: error.message }] }
        }
        throw error
      }
      const validationIssues = validateSettings(mergedNext as unknown as Settings)

      if (validationIssues.length > 0) {
        return { ok: false as const, issues: validationIssues }
      }

      saveSettings(nextUserSettings as unknown as Settings)

      return { ok: true as const, nextUserSettings }
    })

    if ('issues' in outcome) {
      response
        .status(400)
        .setHeader('content-type', 'application/json')
        .send({ error: 'Validation failed', issues: outcome.issues })
      return
    }

    const nextUserSettings = outcome.nextUserSettings
    const updatedChanges = changes.map(({ path }) => ({
      path,
      value: redactSettingsValue(path, getByPath(nextUserSettings, path)),
      reload: getSettingsReloadBehavior(path),
    }))
    try {
      appendSettingsAuditLog({
        action: 'settings.updated',
        changes: updatedChanges.map(({ path, reload }) => ({ path, reload })),
        remoteAddress: request.ip,
      })
    } catch (error) {
      logger.error('Unable to append settings change to the audit log', error)
    }
    await recordAdminAuditFromRequest('settings.updated', request, {
      changes: updatedChanges.map(({ path, reload }) => ({ path, reload })),
    })

    try {
      await this.notificationOutboxRepository.enqueue(OperatorNotificationEventType.SETTINGS_CHANGED, {
        changes: redactSettingsSecrets(
          updatedChanges.map(({ path, value, reload }) => ({ path, value, reload })),
        ),
        remoteAddress: request.ip,
      })
    } catch (error) {
      logger.error('Unable to enqueue settings notification outbox event', error)
    }

    if (changes.length === 1 && !('changes' in validation.value)) {
      const [change] = updatedChanges
      response.status(200).setHeader('content-type', 'application/json').send({ ok: true, ...change })
      return
    }

    response.status(200).setHeader('content-type', 'application/json').send({ ok: true, changes: updatedChanges })
  }
}

const getSettingsReloadBehavior = (rawPath: string): 'hot-reload' | 'restart-required' => {
  // The settings writer trims the path and each of its segments (`' dvm '` names `dvm`), so the path is classified in
  // that form.
  const path = rawPath
    .trim()
    .split('.')
    .map((segment) => segment.trim())
    .join('.')

  // A DVM orchestrator is started for each of dvm.workers and keeps the configuration it started with, so a change to
  // its kinds, command or timeout, or to the list of workers, takes effect at the next start only.
  if (
    path.startsWith('workers.') ||
    path.startsWith('payments') ||
    path.startsWith('network.') ||
    path === 'dvm' ||
    path.startsWith('dvm.')
  ) {
    return 'restart-required'
  }

  return 'hot-reload'
}
