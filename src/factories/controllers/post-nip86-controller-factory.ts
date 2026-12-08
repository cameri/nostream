import { PostNip86Controller } from '../../controllers/nip86/post-nip86-controller'
import { IController } from '../../@types/controllers'
import { getMasterDbClient } from '../../database/client'
import { NotificationOutboxRepository } from '../../repositories/notification-outbox-repository'

export const createPostNip86Controller = (): IController => {
  return new PostNip86Controller(new NotificationOutboxRepository(getMasterDbClient()))
}
