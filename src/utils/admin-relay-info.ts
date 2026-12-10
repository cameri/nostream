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
  loadUserSettings,
  saveSettings,
  validateSettings,
  withSettingsWriteLock,
} from './settings-config'

const logger = createLogger('admin-relay-info')

export type RelayInformationField = 'name' | 'description' | 'icon'

// Every writer of the settings file takes this lock, and the file is read inside it, so a change made while another
// one is being saved is not lost.
export const saveRelayInformationFromRequest = async (
  field: RelayInformationField,
  value: string,
  request: Request,
  notificationOutboxRepository: INotificationOutboxRepository,
  auditDetail?: Record<string, unknown>,
): Promise<void> => {
  await withSettingsWriteLock(() => {
    const userSettings = loadUserSettings() as Settings
    const nextUserSettings = { ...userSettings, info: { ...userSettings.info, [field]: value } } as Settings

    const issues = validateSettings(mergeDeepRight(loadDefaults(), nextUserSettings) as Settings)
    if (issues.length > 0) {
      throw new ValidationError('Validation failed', issues)
    }

    saveSettings(nextUserSettings)
  })

  const changes = [{ path: `info.${field}`, reload: 'hot-reload' as const }]
  // The change is already saved, so a failure to write a log entry must not stop the audit record and the notification.
  try {
    appendSettingsAuditLog({ action: 'settings.updated', changes, remoteAddress: request.ip })
  } catch (error) {
    logger.error('Unable to append relay information settings audit log entry', error)
  }
  await recordAdminAuditFromRequest('settings.updated', request, { changes, ...auditDetail })

  try {
    await notificationOutboxRepository.enqueue(OperatorNotificationEventType.SETTINGS_CHANGED, {
      changes,
      remoteAddress: request.ip,
    })
  } catch (error) {
    logger.error('Unable to enqueue relay information notification outbox event', error)
  }
}
