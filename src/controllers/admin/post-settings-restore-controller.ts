import { Request, Response } from 'express'

import { IController } from '../../@types/controllers'
import { adminSettingsRestoreBodySchema } from '../../schemas/admin-settings-schema'
import { appendSettingsAuditLog, restoreSettingsBackup } from '../../utils/settings-config'
import { createLogger } from '../../factories/logger-factory'
import { validateSchema } from '../../utils/validation'
import { recordAdminAuditFromRequest } from '../../utils/record-admin-audit'

const logger = createLogger('post-admin-settings-restore-controller')

export class PostAdminSettingsRestoreController implements IController {
  public async handleRequest(request: Request, response: Response): Promise<void> {
    const validation = validateSchema(adminSettingsRestoreBodySchema)(request.body)
    if (validation.error) {
      response.status(400).setHeader('content-type', 'application/json').send({ error: 'Invalid request' })
      return
    }

    try {
      await restoreSettingsBackup(validation.value.filename)
      try {
        appendSettingsAuditLog({
          action: 'settings.restored',
          filename: validation.value.filename,
          remoteAddress: request.ip,
        })
      } catch (error) {
        logger.error('Unable to append settings restore to the audit log', error)
      }
      await recordAdminAuditFromRequest('settings.restored', request, { filename: validation.value.filename })

      response.status(200).setHeader('content-type', 'application/json').send({ ok: true, filename: validation.value.filename })
    } catch (error) {
      const message = error instanceof Error ? error.message : 'Restore failed'
      response.status(400).setHeader('content-type', 'application/json').send({ error: message })
    }
  }
}
