import { Request } from 'express'
import { mergeDeepRight } from 'ramda'

import { OperatorNotificationEventType } from '../@types/operator-notifications'
import { INotificationOutboxRepository } from '../@types/repositories'
import { Settings } from '../@types/settings'
import { createLogger } from '../factories/logger-factory'
import { ValidationError } from './admin-moderation'
import { recordAdminAuditFromRequest } from './record-admin-audit'
import {
  appendSettingsAuditLog,
  loadDefaults,
  loadMergedSettings,
  loadUserSettings,
  saveSettings,
  validateSettings,
  withSettingsWriteLock,
} from './settings-config'

const logger = createLogger('admin-ip-block')

const IP_BLACKLIST_PATH = 'limits.connection.ipBlacklist'

export const readBlockedIps = (): string[] => [...(loadMergedSettings().limits?.connection?.ipBlacklist ?? [])]

// Every writer of the settings file takes this lock, and the file is read inside it, so a change made while another
// one is being saved is not lost.
export const saveBlockedIpsFromRequest = async (
  update: (current: string[]) => string[],
  request: Request,
  notificationOutboxRepository: INotificationOutboxRepository,
  auditDetail?: Record<string, unknown>,
): Promise<void> => {
  await withSettingsWriteLock(() => {
    const userSettings = loadUserSettings() as Settings
    const current = [...(userSettings.limits?.connection?.ipBlacklist ?? [])]
    const nextUserSettings = {
      ...userSettings,
      limits: {
        ...userSettings.limits,
        connection: { ...userSettings.limits?.connection, ipBlacklist: update(current) },
      },
    } as Settings

    const issues = validateSettings(mergeDeepRight(loadDefaults(), nextUserSettings) as Settings)
    if (issues.length > 0) {
      throw new ValidationError('Validation failed', issues)
    }

    saveSettings(nextUserSettings)
  })

  const changes = [{ path: IP_BLACKLIST_PATH, reload: 'hot-reload' as const }]
  // The change is already saved, so a failure to write a log entry must not stop the audit record and the notification.
  try {
    appendSettingsAuditLog({ action: 'settings.updated', changes, remoteAddress: request.ip })
  } catch (error) {
    logger.error('Unable to append IP block settings audit log entry', error)
  }
  await recordAdminAuditFromRequest('moderation.action', request, { changes, ...auditDetail })

  try {
    await notificationOutboxRepository.enqueue(OperatorNotificationEventType.SETTINGS_CHANGED, {
      changes,
      remoteAddress: request.ip,
    })
  } catch (error) {
    logger.error('Unable to enqueue IP block notification outbox event', error)
  }
}
