import { IController } from '../../@types/controllers'
import { PostNip86Controller } from '../../controllers/nip86/post-nip86-controller'
import { getMasterDbClient, getReadReplicaDbClient } from '../../database/client'
import { NotificationOutboxRepository } from '../../repositories/notification-outbox-repository'
import { createEventRepository } from '../event-repository-factory'

export const createPostNip86Controller = (): IController => {
  const masterDbClient = getMasterDbClient()

  return new PostNip86Controller(
    new NotificationOutboxRepository(masterDbClient),
    createEventRepository(masterDbClient, getReadReplicaDbClient()),
  )
}
